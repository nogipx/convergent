// Compare the packaged Dart implementation with Rust on shared objects and
// on duplicate deliveries reconstructed from the same wire bytes.
import 'dart:convert' show jsonDecode, jsonEncode, utf8;
import 'dart:io';

import 'package:convergent/convergent.dart';

void main() {
  const payload = JsonCodec<Object?>();
  const mv = MvRegisterCodec(payload);
  final lww = LwwRegisterCodec(payload);
  const grow = GSetCodec(payload);
  const members = OrSetCodec(payload);
  const map = CrdtMapCodec(keyCodec: payload, valueCodec: PnCounterCodec());
  const field = CrdtFieldType<MvRegister<Object?>>('payload');
  final fields = CrdtMapFieldCodec()..register(field, mv);
  final doc = CrdtMapCodec(keyCodec: payload, valueCodec: fields);
  const stamp = Hlc(1, 0, 'a');
  final order = ['z', 'б', 'a', 'z', '𐀀'];
  var counter = PnCounter.empty();
  var context = const CausalContext.empty();
  for (final node in order) {
    final stamp = Hlc(1, 0, node);
    counter = counter.increment(stamp);
    context = context.advance(stamp);
  }
  stdout.writeln(
    jsonEncode({
      'order': order,
      'counterKeys': counter.state.keys.toList(),
      'contextKeys': context.entries.keys.toList(),
      'setValues': GSet.from(order).values.toList(),
      'counterWire': utf8.decode(
        const PnCounterCodec().encodeCanonicalBytes(counter),
      ),
    }),
  );
  for (final value in <Object?>[
    {'k': 1},
    [1, 2],
    {},
    [],
    1,
    1.5,
    'x',
    true,
    null,
  ]) {
    final input = utf8.decode(
      mv.encodeCanonicalBytes(MvRegister<Object?>.single(value, stamp)),
    );
    final first = mv.decode(jsonDecode(input));
    final second = mv.decode(jsonDecode(input));
    final left = LwwRegister<Object?>.fromInner(first);
    final right = LwwRegister<Object?>.fromInner(second);
    final parsed = jsonDecode(input);
    final x = first.values.single.value;
    final y = second.values.single.value;
    final g = GSet<Object?>.from([x]);
    final a = OrSet.deltaAdd(x, stamp);
    final b = OrSet.deltaAdd(y, stamp);
    final m = CrdtMap.deltaPut(x, PnCounter.empty().increment(stamp, 3));
    final n = CrdtMap.deltaPut(y, PnCounter.empty().decrement(stamp, 2));
    final document = CrdtMap.deltaPut(x, field.wrap(first));
    final encoded = doc.encode(document);
    stdout.writeln(
      jsonEncode({
        'input': input,
        'mvSame': mv.encode(first.join(first)),
        'mvFresh': mv.encode(first.join(second)),
        'lwwSame': lww.encode(left.join(left)),
        'lwwFresh': lww.encode(left.join(right)),
        'parsedTwice': mv.encode(mv.decode(parsed).join(mv.decode(parsed))),
        'growFresh': grow.encode(g.join(GSet.deltaAdd(y))),
        'containsFresh': g.contains(y),
        'orSame': members.encode(a.join(a)),
        'orFresh': members.encode(a.join(b)),
        'removeFresh': members.encode(a.join(a.deltaRemoveOf(y))),
        'removeSame': members.encode(a.join(a.deltaRemoveOf(x))),
        'mapAB': map.encode(m.join(n)),
        'mapBA': map.encode(n.join(m)),
        'nestedShared': doc.encode(document.join(doc.decode(encoded))),
        'nestedFresh': doc.encode(
          document.join(doc.decode(jsonDecode(jsonEncode(encoded)))),
        ),
      }),
    );
  }
  for (final (left, right) in <(Object?, Object?)>[
    (0, -0.0),
    (1, 1.0),
    (1, 1.5),
    (true, 1),
    (null, false),
    ('1', 1),
    (9007199254740992, 9007199254740992.0),
    (9007199254740993, 9007199254740992.0),
    (-9223372036854775808, -9223372036854775808.0),
    (9223372036854775807, 9223372036854775808.0),
    (
      {
        'x': [1],
      },
      {
        'x': [1],
      },
    ),
    (['🎵'], ['🎵']),
  ]) {
    final a = OrSet.deltaAdd(left, stamp);
    final leftRegister = MvRegister<Object?>.single(left, stamp);
    final rightRegister = MvRegister<Object?>.single(right, stamp);
    stdout.writeln(
      jsonEncode({
        'pair': [left, right],
        'equal': left == right,
        'values': grow.encode(GSet<Object?>.from([left, right])),
        'contains': a.contains(right),
        'removed': members.encode(a.remove(right)),
        'deltaRemove': members.encode(a.deltaRemoveOf(right)),
        'mv': mv.encode(leftRegister.join(rightRegister)),
        'last': lww.encode(
          LwwRegister.fromInner(leftRegister)
              .join(LwwRegister.fromInner(rightRegister)),
        ),
      }),
    );
  }
  for (final (size, buckets) in [
    (2, 1),
    (33, 3),
    (34, 7),
    (96, 1),
    (512, 7),
    (400, 311),
  ]) {
    final entries = [
      for (var i = 0; i < size; i++)
        [
          [(i * 19 + i ~/ 3) % buckets],
          {
            'v': 1,
            'state': {
              'n': [i, 0],
            },
          },
        ],
    ];
    final raw = {'v': 1, 'entries': entries};
    stdout.writeln(
      jsonEncode({
        'mapInput': raw,
        'encoded': utf8.decode(map.encodeCanonicalBytes(map.decode(raw))),
      }),
    );
  }
}
