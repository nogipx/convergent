#[path = "fugue/reference.rs"]
mod reference;

use convergent::fugue::{Dot, FugueOp, FugueText, LamportClock};
use reference::Reference;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};

struct Random(u64);

impl Random {
    fn index(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 32) as usize) % bound
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.index(i + 1));
        }
    }
}

fn op(rng: &mut Random, len: usize) -> FugueOp<char> {
    if len != 0 && rng.index(10) < 3 {
        FugueOp::RemoveAt(rng.index(len) as isize)
    } else {
        let alphabet = ['a', 'b', 'c', 'я', '🦀', '\u{301}'];
        FugueOp::Insert {
            at: rng.index(len + 1) as isize,
            value: alphabet[rng.index(alphabet.len())],
        }
    }
}

fn apply(
    tree: &mut FugueText,
    model: &mut Reference,
    clock: &mut LamportClock,
    edit: FugueOp<char>,
) -> FugueText {
    match edit {
        FugueOp::Insert { at, value } => {
            model.insert(at as usize, value, clock.clone().tick().unwrap())
        }
        FugueOp::RemoveAt(at) => model.delete(at as usize),
    }
    tree.apply_ops([edit], clock).unwrap()
}

fn edit_session(
    seed: u64,
    base: &FugueText,
    model: &Reference,
    replica: &str,
    steps: usize,
) -> (FugueText, Reference, Vec<FugueText>) {
    let mut rng = Random(seed);
    let mut tree = base.clone();
    let mut reference = model.clone();
    let mut clock = LamportClock::new(replica, base.last_counter());
    let mut deltas = Vec::new();
    for _ in 0..steps {
        let edit = op(&mut rng, tree.len());
        deltas.push(apply(&mut tree, &mut reference, &mut clock, edit));
    }
    reference.check(&tree, seed);
    (tree, reference, deltas)
}

fn base(seed: u64, steps: usize) -> (FugueText, Reference, Vec<FugueText>) {
    edit_session(
        seed,
        &FugueText::default(),
        &Reference::default(),
        "S",
        steps,
    )
}

fn append(base: &FugueText, replica: &str, s: &str) -> FugueText {
    let mut tree = base.clone();
    let mut clock = LamportClock::new(replica, tree.last_counter());
    for c in s.chars() {
        tree.insert(tree.len() as isize, c, clock.tick().unwrap())
            .unwrap();
    }
    tree
}

fn snapshot(tree: &FugueText) -> Value {
    tree.to_json(|c| json!(c))
}
fn restore(value: &Value) -> FugueText {
    FugueText::from_json(value, |v| {
        v.as_str()
            .and_then(|s| s.chars().next())
            .ok_or("expected char")
    })
    .unwrap()
}
fn hash(tree: &FugueText) -> u64 {
    let mut h = DefaultHasher::new();
    tree.hash(&mut h);
    h.finish()
}

#[test]
fn algorithm_one_matches_individual_nodes_after_local_edits_and_concurrent_joins() {
    for seed in 0..200 {
        base(seed, 40);
        let (shared, reference, _) = base(seed, 5 + seed as usize % 8);
        let (a, ra, _) = edit_session(
            13 * seed + 1,
            &shared,
            &reference,
            "A",
            15 + seed as usize % 15,
        );
        let (b, rb, _) = edit_session(
            13 * seed + 2,
            &shared,
            &reference,
            "B",
            29 - seed as usize % 15,
        );
        ra.joined(&rb).check(&a.joined(&b).unwrap(), seed);
        rb.joined(&ra).check(&b.joined(&a).unwrap(), seed);
    }
}

#[test]
fn examples_from_figures_one_four_and_six() {
    let empty = FugueText::default();
    let milk = append(&empty, "S", "milk\n");
    let eggs = append(&milk, "A", "eggs\n");
    let bread = append(&milk, "B", "bread\n");
    assert!(matches!(
        eggs.joined(&bread).unwrap().text().as_str(),
        "milk\neggs\nbread\n" | "milk\nbread\neggs\n"
    ));
    let mut f = append(&empty, "A", "a")
        .joined(&append(&empty, "B", "b"))
        .unwrap();
    assert_eq!(f.text(), "ab");
    let g = Dot::new(2, "C");
    f.insert(1, 'g', g.clone()).unwrap();
    assert_eq!(f.text(), "agb");
    f.insert(1, 'h', Dot::new(3, "C")).unwrap();
    assert_eq!(f.text(), "ahgb");
    let blocks = f.raw_blocks();
    assert_eq!(
        (&blocks[2].parent, blocks[2].right),
        (&Dot::new(1, "A"), true)
    );
    assert_eq!((&blocks[3].parent, blocks[3].right), (&g, false));
    let mut ac = append(&empty, "r1", "A")
        .joined(&append(&empty, "r3", "C"))
        .unwrap();
    assert_eq!(ac.text(), "AC");
    ac.insert(1, 'X', Dot::new(2, "r1")).unwrap();
    assert_eq!(ac.text(), "AXC");
    assert_eq!(
        ac.joined(&append(&empty, "r2", "B")).unwrap().text(),
        "AXBC"
    );
}

#[test]
fn figure_seven_distinguishes_fugue_from_fuguemax() {
    let empty = FugueText::default();
    let a = append(&empty, "r1", "A");
    let b = append(&empty, "r2", "B");
    let c = append(&empty, "r3", "C");
    let mut ac = a.joined(&c).unwrap();
    let mut ab = a.joined(&b).unwrap();
    // Both insert after A, with different right origins. Choose Y's id
    // below X's id to expose the ordering difference described in §5.3.
    ac.insert(1, 'X', Dot::new(3, "r1")).unwrap();
    ab.insert(1, 'Y', Dot::new(2, "r2")).unwrap();
    assert_eq!(ac.text(), "AXC");
    assert_eq!(ab.text(), "AYB");
    assert_eq!(ac.joined(&ab).unwrap().text(), "AYXBC");
    assert_eq!(ab.joined(&ac).unwrap().text(), "AYXBC");
}

#[test]
fn multi_edit_deltas_reconstruct_each_batch_and_compose() {
    for seed in 0..200 {
        let (base, mut model, _) = base(seed, 8);
        let mut tree = base.clone();
        let mut rng = Random(seed);
        let mut clock = LamportClock::new("author", base.last_counter());
        let mut model_clock = clock.clone();
        let mut accumulated = FugueText::default();
        for _ in 0..4 {
            let before = tree.clone();
            let mut edits = Vec::new();
            let mut len = tree.len();
            for _ in 0..1 + rng.index(8) {
                let edit = op(&mut rng, len);
                match edit {
                    FugueOp::Insert { at, value } => {
                        model.insert(at as usize, value, model_clock.tick().unwrap());
                        len += 1;
                    }
                    FugueOp::RemoveAt(at) => {
                        model.delete(at as usize);
                        len -= 1;
                    }
                }
                edits.push(edit);
            }
            let delta = tree.apply_ops(edits, &mut clock).unwrap();
            model.check(&tree, seed);
            assert_eq!(before.joined(&delta).unwrap(), tree);
            assert_eq!(tree.joined(&delta).unwrap(), tree);
            accumulated = convergent::Crdt::compose(&accumulated, &delta).unwrap();
            assert_eq!(base.joined(&accumulated).unwrap(), tree);
        }
    }
}

#[test]
fn simple_model_append_prepend_middle_and_reinsert_across_a_tombstone() {
    let mut model = Reference::default();
    let mut tree = FugueText::default();
    let mut clock = LamportClock::new("A", 0);
    for (at, value, expected) in [(0, 'c', "c"), (0, 'a', "ac"), (1, 'b', "abc")] {
        apply(
            &mut tree,
            &mut model,
            &mut clock,
            FugueOp::Insert { at, value },
        );
        model.check(&tree, 0);
        assert_eq!(tree.text(), expected);
    }
    apply(&mut tree, &mut model, &mut clock, FugueOp::RemoveAt(1));
    model.check(&tree, 0);
    assert_eq!(tree.text(), "ac");
    apply(
        &mut tree,
        &mut model,
        &mut clock,
        FugueOp::Insert { at: 1, value: 'B' },
    );
    model.check(&tree, 0);
    assert_eq!(tree.text(), "aBc");
    clock.observe(100);
    assert_eq!(clock.tick().unwrap(), Dot::new(101, "A"));
    assert!(Dot::origin() < Dot::new(1, "A"));
    assert!(Dot::new(1, "\u{10000}") < Dot::new(1, "\u{e000}"));
}

#[test]
fn concurrent_runs_remain_contiguous_in_all_typing_directions() {
    for seed in 0..300 {
        let (base, _, _) = base(seed, 8);
        let mut rng = Random(seed);
        let at = rng.index(base.len() + 1);
        for backward_a in [false, true] {
            for backward_b in [false, true] {
                let run = |chars: &[char], replica, backward| {
                    let mut tree = base.clone();
                    let mut clock = LamportClock::new(replica, base.last_counter());
                    for i in 0..chars.len() {
                        let (pos, value) = if backward {
                            (at, chars[chars.len() - 1 - i])
                        } else {
                            (at + i, chars[i])
                        };
                        tree.insert(pos as isize, value, clock.tick().unwrap())
                            .unwrap();
                    }
                    tree
                };
                let a = run(&['A', 'B', 'C', 'D'], "A", backward_a);
                let b = run(&['1', '2', '3', '4'], "B", backward_b);
                let prefix: String = base.text().chars().take(at).collect();
                let suffix: String = base.text().chars().skip(at).collect();
                let result = a.joined(&b).unwrap();
                assert_eq!(result, b.joined(&a).unwrap());
                assert!(
                    [
                        format!("{prefix}ABCD1234{suffix}"),
                        format!("{prefix}1234ABCD{suffix}")
                    ]
                    .contains(&result.text()),
                    "seed {seed}"
                );
            }
        }
    }
}

#[test]
fn three_replica_laws_batches_and_scrambled_duplicate_delivery() {
    for seed in 0..200 {
        let (shared, model, mut messages) = base(seed, 8);
        let mut heads = Vec::new();
        let mut oracle = model.clone();
        for (i, id) in ["A", "B", "C"].into_iter().enumerate() {
            let (tree, branch, deltas) = edit_session(seed * 7 + i as u64, &shared, &model, id, 18);
            let mut receiver = shared.clone();
            for batch in deltas.chunks(2) {
                let composed = batch[0].joined(&batch[1]).unwrap();
                let sequential = receiver
                    .joined(&batch[0])
                    .unwrap()
                    .joined(&batch[1])
                    .unwrap();
                receiver.merge(&composed).unwrap();
                assert_eq!(receiver, sequential, "seed {seed}");
                receiver.merge(&composed).unwrap();
                assert_eq!(receiver, sequential);
            }
            assert_eq!(receiver, tree);
            heads.push(tree);
            messages.extend(deltas);
            oracle = oracle.joined(&branch);
        }
        let expected = heads[0]
            .joined(&heads[1])
            .unwrap()
            .joined(&heads[2])
            .unwrap();
        assert_eq!(
            expected,
            heads[0]
                .joined(&heads[2].joined(&heads[1]).unwrap())
                .unwrap()
        );
        assert_eq!(expected, expected.joined(&expected).unwrap());
        oracle.check(&expected, seed);
        let mut rng = Random(seed);
        for _ in 0..3 {
            rng.shuffle(&mut messages);
            let mut receiver = FugueText::default();
            for delta in &messages {
                receiver.merge(delta).unwrap();
                if rng.index(3) == 0 {
                    receiver.merge(delta).unwrap();
                }
            }
            assert_eq!(receiver, expected, "seed {seed}");
            assert_eq!(receiver.orphan_block_count(), 0);
            assert_eq!(receiver.encode(), expected.encode());
            assert_eq!(snapshot(&receiver), snapshot(&expected));
            assert_eq!(hash(&receiver), hash(&expected));
        }
    }
}

#[test]
fn independent_workers_exchange_only_serialized_state() {
    for seed in 0..40 {
        let (base, model, _) = base(seed, 10);
        let wire = serde_json::to_vec(&snapshot(&base)).unwrap();
        let workers: Vec<_> = ["A", "B", "C"]
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                let wire = wire.clone();
                std::thread::spawn(move || {
                    let mut tree = restore(&serde_json::from_slice(&wire).unwrap());
                    let mut rng = Random(seed * 3 + i as u64);
                    let mut clock = LamportClock::new(id, tree.last_counter());
                    for _ in 0..25 {
                        let edit = op(&mut rng, tree.len());
                        tree.apply_ops([edit], &mut clock).unwrap();
                    }
                    serde_json::to_vec(&snapshot(&tree)).unwrap()
                })
            })
            .collect();
        let mut oracle = model.clone();
        let states: Vec<_> = workers
            .into_iter()
            .enumerate()
            .map(|(i, w)| {
                let (_, branch, _) =
                    edit_session(seed * 3 + i as u64, &base, &model, ["A", "B", "C"][i], 25);
                oracle = oracle.joined(&branch);
                restore(&serde_json::from_slice(&w.join().unwrap()).unwrap())
            })
            .collect();
        for order in [[0, 1, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let mut replica = FugueText::default();
            for i in order {
                replica.merge(&states[i]).unwrap();
            }
            oracle.check(&replica, seed);
        }
    }
}

#[test]
fn stable_positions_json_binary_and_pruning_preserve_the_projection() {
    for seed in 0..300 {
        let (tree, model, _) = base(seed, 35);
        let json_copy = restore(&snapshot(&tree));
        let bytes = tree.encode();
        let (binary_copy, used) = FugueText::decode(&bytes).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(tree, json_copy);
        assert_eq!(tree, binary_copy);
        model.check(&binary_copy, seed);
        let stable = tree.dots().collect::<BTreeSet<_>>();
        let pruned = tree.prune(&stable).unwrap();
        assert_eq!(pruned.text(), tree.text());
        assert_eq!(pruned.orphan_block_count(), 0);
        assert_eq!(pruned, pruned.prune(&stable).unwrap());
        assert_eq!(tree.prune(&BTreeSet::new()).unwrap(), tree);
        for (i, id) in model.visible().into_iter().enumerate() {
            assert_eq!(tree.position_at(i).unwrap(), id);
            assert_eq!(tree.index_of(&id), Some(i));
            assert!(tree.is_live(&id));
            let new = Dot::new(tree.last_counter() + 1, "cursor");
            let mut indexed = tree.clone();
            indexed.insert((i + 1) as isize, '!', new.clone()).unwrap();
            let mut anchored = tree.clone();
            anchored.insert_after(&id, '!', new).unwrap();
            assert_eq!(anchored, indexed);
            assert_eq!(anchored.index_of(&id), Some(i));
        }
    }
}

#[test]
fn tombstoned_anchor_gc_barrier_and_orphan_healing() {
    let parent = append(&FugueText::default(), "P", "p");
    let id = parent.position_at(0).unwrap();
    let mut remote = parent.clone();
    let child = remote
        .apply_ops(
            [FugueOp::Insert { at: 1, value: 'c' }],
            &mut LamportClock::new("C", 1),
        )
        .unwrap();
    assert_eq!(child.orphan_block_count(), 1);
    assert!(child.is_empty());
    assert_eq!(child.joined(&parent).unwrap(), remote);
    let mut deleted = parent.clone();
    deleted.delete_dot(&id);
    assert_ne!(parent, deleted);
    let stable = BTreeSet::from([id.clone()]);
    assert_eq!(deleted.prune(&stable).unwrap().element_count(), 0);
    assert_eq!(deleted.prune(&BTreeSet::new()).unwrap(), deleted);
    let premature = deleted.prune(&stable).unwrap().joined(&child).unwrap();
    assert_eq!(premature.orphan_block_count(), 1);
    assert!(premature.is_empty());
    let safe = deleted.joined(&child).unwrap().prune(&stable).unwrap();
    assert_eq!(safe.text(), "c");
    assert_eq!(safe.element_count(), 2);
    deleted.insert_after(&id, 'x', Dot::new(2, "X")).unwrap();
    assert_eq!(deleted.text(), "x");
    assert_eq!(deleted.index_of(&id), None);
    assert_eq!(deleted.value_at_dot(&id), Some(&'p'));
    assert!(!deleted.is_live(&id));
}

#[derive(Clone)]
struct Branch {
    tree: FugueText,
    reference: Reference,
    clock: LamportClock,
    deltas: Vec<FugueText>,
}

fn branches(shared: &FugueText, reference: &Reference, replica: &str, value: char) -> Vec<Branch> {
    let mut histories = vec![Branch {
        tree: shared.clone(),
        reference: reference.clone(),
        clock: LamportClock::new(replica, shared.last_counter()),
        deltas: Vec::new(),
    }];
    for _ in 0..2 {
        let mut next = Vec::new();
        for history in histories {
            let len = history.tree.len() as isize;
            let edits = (0..=len)
                .map(|at| FugueOp::Insert { at, value })
                .chain((0..len).map(FugueOp::RemoveAt));
            for edit in edits {
                let mut branch = history.clone();
                let delta = apply(
                    &mut branch.tree,
                    &mut branch.reference,
                    &mut branch.clock,
                    edit,
                );
                branch.deltas.push(delta);
                next.push(branch);
            }
        }
        histories = next;
    }
    histories
}

#[test]
fn all_two_edit_forks_and_every_delivery_order() {
    let shared = append(&FugueText::default(), "S", "s");
    let mut model = Reference::default();
    model.insert(0, 's', Dot::new(1, "S"));
    let a = branches(&shared, &model, "A", 'a');
    let b = branches(&shared, &model, "B", 'b');
    let mut schedules = 0;
    for left in &a {
        for right in &b {
            let expected = left.tree.joined(&right.tree).unwrap();
            left.reference
                .joined(&right.reference)
                .check(&expected, schedules);
            let deltas = [
                &left.deltas[0],
                &left.deltas[1],
                &right.deltas[0],
                &right.deltas[1],
            ];
            for i in 0..4 {
                for j in (0..4).filter(|&j| j != i) {
                    for k in (0..4).filter(|&k| k != i && k != j) {
                        let last = 6 - i - j - k; // 0+1+2+3
                        let mut peer = shared.clone();
                        for index in [i, j, k, last] {
                            peer.merge(deltas[index]).unwrap();
                            let once = peer.clone();
                            peer.merge(deltas[index]).unwrap();
                            assert_eq!(peer, once);
                        }
                        assert_eq!(peer, expected, "schedule {schedules}");
                        assert_eq!(peer.orphan_block_count(), 0);
                        schedules += 1;
                    }
                }
            }
        }
    }
    assert_eq!(schedules, 11 * 11 * 24);
}

#[test]
fn block_storage_tombstones_and_cursor_boundaries() {
    let empty = FugueText::default();
    assert_eq!(hash(&empty), hash(&FugueText::default()));
    assert!(!convergent::Mutator::new(empty.clone()).has_pending_delta());
    let mut hello = append(&empty, "A", "hello");
    assert_eq!(hello.block_count(), 1);
    let mut clock = LamportClock::new("A", 0);
    clock.observe_all(hello.dots());
    assert_eq!(clock.value(), 5);
    clock.observe(2);
    assert_eq!(clock.value(), 5);
    assert!(Dot::new(1, "A") < Dot::new(1, "B") && Dot::new(1, "B") < Dot::new(2, "A"));
    let h = hello.position_at(0).unwrap();
    let e = hello.position_at(1).unwrap();
    hello.insert(1, 'X', clock.tick().unwrap()).unwrap();
    assert_eq!(hello.text(), "hXello");
    assert_eq!(hello.block_count(), 2);
    assert_eq!(hello.index_of(&e), Some(2));
    hello.delete_at(2);
    hello.insert(2, 'E', clock.tick().unwrap()).unwrap();
    assert_eq!(hello.text(), "hXEllo");
    assert_eq!(hello.index_of(&h), Some(0));
    assert_eq!(hello.position_at(hello.len()), None);
    let before = hello.clone();
    assert!(hello.insert(1, '!', h).is_err());
    assert_eq!(hello, before);
    assert_eq!(hello.joined(&empty).unwrap(), hello);
    let mut prepend = empty;
    for c in "abc".chars() {
        prepend
            .insert_after(&Dot::origin(), c, clock.tick().unwrap())
            .unwrap();
    }
    assert_eq!(prepend.text(), "cba");
    assert_eq!(prepend.block_count(), 3);
}

#[test]
fn binary_size_rle_generic_codec_and_single_scalar_contract() {
    use convergent::codec::{Codec, FugueCodec, IntCodec};
    use convergent::fugue::{Fugue, FugueTextBinaryCodec};
    let mut tree = FugueText::default();
    let mut clock = LamportClock::new("device-abcdef", 0);
    for i in 0..20_000 {
        tree.insert(i, (b'a' + (i % 26) as u8) as char, clock.tick().unwrap())
            .unwrap();
        if i == 9_999 {
            assert_eq!(snapshot(&tree)["b"].as_array().unwrap().len(), 1);
        }
    }
    for i in 0..2_000 {
        tree.insert(
            ((i * 7919) % tree.len()) as isize,
            'e',
            clock.tick().unwrap(),
        )
        .unwrap();
    }
    let bytes = tree.encode();
    assert!(bytes.len() < 3 * tree.len());
    assert_eq!(FugueText::decode(&bytes).unwrap(), (tree, bytes.len()));
    let mut numbers = Fugue::<i64>::default();
    for i in 0..20 {
        numbers.insert(i, i as i64, clock.tick().unwrap()).unwrap();
    }
    for _ in 0..5 {
        numbers.delete_at(7);
    }
    let codec = FugueCodec(IntCodec);
    let wire = codec.encode(&numbers).unwrap();
    assert_eq!(wire["b"][0][6], json!([7, 5]));
    assert_eq!(codec.decode(&wire).unwrap(), numbers);
    let mut invalid = Fugue::<String>::default();
    invalid
        .insert(0, "ab".into(), clock.tick().unwrap())
        .unwrap();
    assert!(FugueTextBinaryCodec
        .decode(&FugueTextBinaryCodec.encode(&invalid))
        .is_err());
}
