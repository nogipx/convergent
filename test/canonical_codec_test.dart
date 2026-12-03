// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
//
// SPDX-License-Identifier: MIT

import 'dart:convert'
    show JsonUnsupportedObjectError, jsonDecode, jsonEncode, utf8;

import 'package:convergent/convergent.dart';
import 'package:test/test.dart';

const _a = Hlc(2, 0, 'A');
const _b = Hlc(10, 0, 'B');
const _c = Hlc(20, 0, 'C');

typedef _Key = ({String name, int index});

final class _KeyCodec implements Codec<_Key> {
  const _KeyCodec({required this.indexFirst});

  final bool indexFirst;

  @override
  Object? encode(_Key key) => indexFirst
      ? {'index': key.index, 'name': key.name}
      : {'name': key.name, 'index': key.index};

  @override
  _Key decode(Object? json) => switch (json) {
    {'name': final String name, 'index': final int index} => (
      name: name,
      index: index,
    ),
    _ => throw const FormatException('Expected an indexed name'),
  };
}

void main() {
  test('custom map keys have identical UTF-8 bytes on both replicas', () {
    const first = CrdtMapCodec<_Key, GSet<String>>(
      keyCodec: _KeyCodec(indexFirst: true),
      valueCodec: GSetCodec<String>(StringCodec()),
    );
    const second = CrdtMapCodec<_Key, GSet<String>>(
      keyCodec: _KeyCodec(indexFirst: false),
      valueCodec: GSetCodec<String>(StringCodec()),
    );
    final old = second.decode({
      'v': 1,
      'entries': [
        [
          {'name': 'Б', 'index': 2},
          {
            'v': 1,
            'values': ['z', 'a'],
          },
        ],
        [
          {'name': 'А', 'index': 1},
          {'v': 1, 'values': <String>[]},
        ],
      ],
    });
    final other = CrdtMap<_Key, GSet<String>>.empty()
        .put((name: 'А', index: 1), GSet<String>.empty())
        .put((name: 'Б', index: 2), GSet<String>.from(['a', 'z']));
    const golden =
        '{"entries":[[{"index":1,"name":"А"},{"v":1,"values":[]}],'
        '[{"index":2,"name":"Б"},{"v":1,"values":["a","z"]}]],"v":1}';
    expect(old, other);
    expect(first.encodeCanonicalBytes(other), utf8.encode(golden));
    expect(second.encodeCanonicalBytes(old), utf8.encode(golden));
    expect(first.decode(jsonDecode(golden)), other);
  });

  test('canonical JSON orders object members and preserves list order', () {
    const codec = JsonCodec<Object?>();
    final value = {
      '2': [true, null],
      '10': {
        'z': 'й\n',
        'a': [2, 1],
      },
    };
    expect(
      utf8.decode(codec.encodeCanonicalBytes(value)),
      r'{"10":{"a":[2,1],"z":"й\n"},"2":[true,null]}',
    );
    expect(
      codec.encodeCanonicalBytes([1, 2]),
      isNot(codec.encodeCanonicalBytes([2, 1])),
    );
  });

  test('equal finite numbers have one spelling on VM and JavaScript', () {
    const codec = JsonCodec<Object?>();
    // 2^60 is exactly representable but has a rounded display string in JS.
    final values = [1.0, -0.0, 0.125, 1e-7, 1e21, 1152921504606846976.0];
    expect(
      utf8.decode(codec.encodeCanonicalBytes(values)),
      '[1,0,0.125,1e-7,1000000000000000000000,1152921504606846976]',
    );
    expect(codec.encodeCanonicalBytes(1), codec.encodeCanonicalBytes(1.0));
    const scalar = JsonCodec<double>();
    final decoded = jsonDecode(utf8.decode(scalar.encodeCanonicalBytes(4.0)));
    expect(scalar.decode(decoded), isA<double>());
    for (final value in [
      double.nan,
      double.infinity,
      double.negativeInfinity,
    ]) {
      expect(
        () => codec.encodeCanonicalBytes(value),
        throwsA(isA<JsonUnsupportedObjectError>()),
      );
    }
  });

  test('packed contexts accept old ordering and encode in stable order', () {
    const clock = Hlc(2, 1152921504606846976, 'A');
    const packed = '2-1152921504606846976-A';
    expect(clock.pack(), packed);
    expect(Hlc.unpack(packed), clock);
    final seen = CausalContext.unpack('B=10-0-B;A=2-0-A');
    final reverse = const CausalContext.empty().advance(_a).advance(_b);
    expect(seen, reverse);
    expect(seen.pack(), 'A=2-0-A;B=10-0-B');
    expect(seen.hashCode, reverse.hashCode);
    expect(DotSet.unpack('10-0-B;2-0-A').pack(), '2-0-A;10-0-B');
  });

  test('counter and grow-only set accept unsorted v1 states', () {
    const counterCodec = PnCounterCodec();
    final counter = counterCodec.decode({
      'v': 1,
      'state': {
        'B': [0, 3],
        'A': [2, 0],
      },
    });
    final a = PnCounter.empty().increment(_a, 2);
    final b = PnCounter.empty().decrement(_b, 3);
    expect(counter, a.join(b));
    expect(
      jsonEncode(counterCodec.encode(counter)),
      jsonEncode(counterCodec.encode(a.join(b))),
    );
    const setCodec = GSetCodec<String>(StringCodec());
    final set = setCodec.decode({
      'v': 1,
      'values': ['z', 'a'],
    });
    expect(setCodec.encode(set), {
      'v': 1,
      'values': ['a', 'z'],
    });
  });

  test('observed removals and concurrent writes survive ordering', () {
    const setCodec = OrSetCodec<String>(StringCodec());
    final stale = OrSet<String>.empty().add('removed', _a);
    final b = stale.remove('removed').add('same', _b);
    final c = OrSet<String>.empty().add('same', _c);
    final merged = setCodec.encode(b.join(c));
    expect(jsonEncode(merged), jsonEncode(setCodec.encode(c.join(b))));
    final read = setCodec.decode(jsonDecode(jsonEncode(merged))).join(stale);
    expect(read.dots.length, 2);
    expect(read.values, {'same'});
    expect(read.context.dots, {_a, _b, _c});

    const registerCodec = MvRegisterCodec<String>(StringCodec());
    final x = MvRegister.single('x', _b);
    final y = MvRegister.single('y', _c);
    expect(
      jsonEncode(registerCodec.encode(x.join(y))),
      jsonEncode(registerCodec.encode(y.join(x))),
    );
  });

  test('merging copies of an LWW winner retains both causal contexts', () {
    final codec = LwwRegisterCodec<String>(const StringCodec());
    final winner = LwwRegister.single('latest', _c);
    final seenA = winner.join(LwwRegister.single('a', _a));
    final seenB = winner.join(LwwRegister.single('b', _b));
    expect(seenA, isNot(seenB));
    final merged = seenA.join(seenB);
    expect(
      merged.inner.values.single.context.entries.keys,
      unorderedEquals(['A', 'B']),
    );
    expect(merged, seenB.join(seenA));
    expect(
      jsonEncode(codec.encode(merged)),
      jsonEncode(codec.encode(seenB.join(seenA))),
    );
    expect(winner.join(merged), merged);
    expect(merged.hashCode, seenB.join(seenA).hashCode);
  });

  test('an LWW supersession retains observations across merge groupings', () {
    final a = LwwRegister.single('a', _a);
    final b = LwwRegister.single('b', _b);
    final c = b.set('c', _c, const CausalContext.empty().advance(_b));
    final codec = LwwRegisterCodec<String>(const StringCodec());
    final left = a.join(b).join(c);
    final right = a.join(b.join(c));
    expect(left.value, 'c');
    expect(
      left.inner.values.single.context.entries.keys,
      unorderedEquals(['A', 'B']),
    );
    expect(codec.encodeCanonicalBytes(left), codec.encodeCanonicalBytes(right));
    expect(left.join(b).join(a), left);
  });

  test(
    'an MV register combines the contexts for one write before dominance',
    () {
      final a = MvRegister.single('old', _a);
      final partial = MvRegister.single(
        'current',
        _c,
        context: const CausalContext.empty().advance(_a),
      );
      final other = MvRegister.single(
        'current',
        _c,
        context: const CausalContext.empty().advance(_b),
      );
      final merged = partial.join(other);
      expect(merged, other.join(partial));
      expect(
        merged.values.single.context.entries.keys,
        unorderedEquals(['A', 'B']),
      );
      expect(other.join(a).join(partial), merged);
      expect(partial, isNot(other));
    },
  );
}
