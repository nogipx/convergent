// Live oracle for independently replayed document edits in differential.rs.
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:convergent/convergent.dart';

typedef Document = CrdtMap<String, CrdtMapField>;
const multi = CrdtFieldType<MvRegister<int>>('multi');
const last = CrdtFieldType<LwwRegister<int>>('last');
const members = CrdtFieldType<OrSet<int>>('members');
const count = CrdtFieldType<PnCounter>('count');
const history = CrdtFieldType<GSet<int>>('history');

void main() {
  for (final packed in [
    '0xFF-0X02-node-1',
    '+0x0F-+0003-node',
    '0xFFFFFFFFFFFFFFFF-0-node',
    ' 3 - 4 -node',
    '0x-0-node',
    '++1-0-node',
    '0x10000000000000000-0-node',
  ]) {
    stdout.writeln(jsonEncode({'packed': packed, 'clock': _normalize(packed)}));
  }
  for (final (wall, skew, remote) in [
    (100, -1, 100),
    (0x7ffffffffffffffe, 2, 0x7fffffffffffffff),
    (100, 5, 105),
    (100, 5, 106),
  ]) {
    final actual = Hlc(
      wall,
      1,
      'A',
    ).receive(Hlc(remote, 7, 'B'), wall, maxSkewMs: skew);
    stdout.writeln(
      jsonEncode({
        'wall': wall,
        'skew': skew,
        'remote': remote,
        'clock': actual.pack(),
      }),
    );
  }
  final fields = CrdtMapFieldCodec()
    ..register(multi, const MvRegisterCodec(IntCodec()))
    ..register(last, LwwRegisterCodec(const IntCodec()))
    ..register(members, const OrSetCodec(IntCodec()))
    ..register(count, const PnCounterCodec())
    ..register(history, const GSetCodec(IntCodec()));
  final codec = CrdtMapCodec(keyCodec: const StringCodec(), valueCodec: fields);
  for (var seed = 0; seed < 32; seed++) {
    final rng = Random(seed);
    final peers = List.generate(3, (_) => Document.empty());
    final messages = <Document>[];
    for (var step = 0; step < 64; step++) {
      final author = rng.nextInt(3);
      var doc = peers[author];
      final row = <String, Object>{
        'seed': seed,
        'step': step,
        'author': author,
      };
      if (messages.isNotEmpty && rng.nextInt(3) == 0) {
        final index = rng.nextInt(messages.length);
        row['deliver'] = index;
        doc = doc.join(messages[index]);
      } else {
        final stamp = Hlc(step + 1, 0, 'r$author');
        final value = rng.nextInt(5);
        final observe = rng.nextBool();
        final add = rng.nextBool();
        final increment = rng.nextBool();
        row.addAll({
          'value': value,
          'observe': observe,
          'add': add,
          'increment': increment,
        });
        final mv = doc['multi'] == null
            ? MvRegister<int>.empty()
            : multi.read(doc['multi']!);
        final lww = doc['last'] == null
            ? LwwRegister<int>.empty()
            : last.read(doc['last']!);
        final set = doc['members'] == null
            ? OrSet<int>.empty()
            : members.read(doc['members']!);
        final counter = doc['count'] == null
            ? PnCounter.empty()
            : count.read(doc['count']!);
        var seen = const CausalContext.empty();
        if (observe) {
          for (final head in mv.values) {
            seen = seen.advance(head.hlc);
          }
        }
        final delta = Document.empty()
            .put('multi', multi.wrap(mv.set(value, stamp, seen)))
            .put('last', last.wrap(lww.set(value, stamp, seen)))
            .put(
              'members',
              members.wrap(
                add ? OrSet.deltaAdd(value, stamp) : set.deltaRemoveOf(value),
              ),
            )
            .put(
              'count',
              count.wrap(
                increment
                    ? counter.deltaIncrement(stamp, value)
                    : counter.deltaDecrement(stamp, value),
              ),
            )
            .put('history', history.wrap(GSet.from([value])));
        row['delta'] = utf8.decode(codec.encodeCanonicalBytes(delta));
        messages.add(delta);
        doc = doc.join(delta);
      }
      peers[author] = doc;
      row['state'] = utf8.decode(codec.encodeCanonicalBytes(doc));
      stdout.writeln(jsonEncode(row));
    }
  }
}

String? _normalize(String packed) {
  try {
    return Hlc.unpack(packed).pack();
  } on FormatException {
    return null;
  }
}
