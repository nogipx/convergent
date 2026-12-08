# convergent-rs

Convergent provides conflict-free replicated data types (CRDTs) for applications that accept edits offline. Each replica can merge a peer's state or a delta containing a single change. The application chooses how to store and deliver those changes.

## Installation

The Cargo package is `convergent-rs` and shares its version with the Dart package. In Rust source, import its types with `use convergent::…`. To install a release from crates.io, add the following to your application's `Cargo.toml`.

```toml
[dependencies]
convergent-rs = "0.7.0"
```

To install directly from the Git repository, run `cargo add --git https://github.com/nogipx/convergent.git convergent-rs`.

## Merging offline edits

Suppose two devices share a set of tags. The laptop removes `"urgent"` while the phone adds it again offline. An observed-remove set removes only the additions the laptop has seen, so the phone's concurrent addition survives.

```rust
use convergent::{Hlc, OrSet};

let original = OrSet::delta_add("urgent", Hlc::new(1, 0, "laptop"));
let removal = original.delta_remove(&"urgent");
let addition = OrSet::delta_add("urgent", Hlc::new(2, 0, "phone"));

let laptop = original.join(&removal).join(&addition);
let phone = original.join(&addition).join(&removal);

assert!(laptop.contains(&"urgent"));
assert_eq!(laptop, phone);
assert_eq!(laptop.join(&addition), laptop);
```

Give each replica a stable, unique ID. Advance its hybrid logical clock (`Hlc`) for each new add or register write. `Mutator` can accumulate local deltas for transmission while applying incoming deltas to the replica.

## Collaborative text

`FugueText` stores a sequence of Unicode scalar values. A batch of edits returns a delta that another replica can merge. Its binary codec preserves the identifiers needed for subsequent edits.

```rust
use convergent::fugue::{FugueOp, FugueText, LamportClock};

let mut draft = FugueText::default();
let mut clock = LamportClock::new("laptop", 0);
let delta = draft.apply_ops(
    [FugueOp::Insert { at: 0, value: 'R' }, FugueOp::Insert { at: 1, value: 'é' }],
    &mut clock,
).unwrap();

let bytes = delta.encode();
let (received, consumed) = FugueText::decode(&bytes).unwrap();
assert_eq!(consumed, bytes.len());

let mut peer = FugueText::default();
peer.join(&received).unwrap();
assert_eq!(peer.text(), "Ré");
```

Keep each replica's Lamport counter with its text state. When a replica receives a delta, advance its own clock with `clock.observe_all(received.dots())` before authoring further edits.

## Choosing a type

| Type | Merge behavior |
| --- | --- |
| `MvRegister<T>` | Retains concurrent writes so the application can resolve them. |
| `LwwRegister<T>` | Selects the winning write by hybrid logical clock and retains causal observations. |
| `GSet<T>` / `OrSet<T>` | Accumulate additions, or support removal of observed additions. |
| `PnCounter` | Combines per-replica increments and decrements. |
| `CrdtMap<K, V>` | Merges each value independently. Use `CrdtMapField` for documents with several field types. |
| `fugue::Fugue<T>` | Merges ordered sequence edits. `FugueText` specializes it for text. |

## Dart interoperability

Use the same payload codecs on both sides. The `codec` module provides versioned JSON snapshots and canonical UTF-8 bytes. The binary Fugue text format is shared with the Dart package. The repository tests both implementations on the same edit histories and compares the resulting states, deltas and encoded bytes. [Dart package](https://pub.dev/packages/convergent) · [Compatibility tests](https://github.com/nogipx/convergent/blob/main/rust/VERIFICATION.md)

## License

The crate uses the MIT license. The Dart VM sort adaptation used by the canonical codec carries the BSD 3-Clause license. [MIT](https://github.com/nogipx/convergent/blob/main/rust/LICENSE) · [BSD 3-Clause](https://github.com/nogipx/convergent/blob/main/rust/LICENSE-DART)
