// Run from the repository root after dart pub get.
// dart --packages=.dart_tool/package_config.json rust/tests/dart_vectors.dart
import 'dart:convert' show jsonDecode, JsonEncoder, utf8;
import 'dart:io';

import 'package:convergent/convergent.dart';
import 'package:convergent/fugue.dart' as f;

void main() {
  final vectors = <String, Object>{};
  void record<T>(String name, Codec<T> codec, T state) {
    final snapshot = utf8.decode(codec.encodeCanonicalBytes(state));
    final decoded = codec.decode(jsonDecode(snapshot));
    if (utf8.decode(codec.encodeCanonicalBytes(decoded)) != snapshot) {
      throw StateError('Dart round trip failed for $name');
    }
    vectors[name] = snapshot;
  }

  const a = Hlc(10, 0, 'mobile-a'), b = Hlc(10, 0, '桌面');
  const empty = CausalContext.empty();
  final seen = empty.advance(a).advance(b);
  const s = StringCodec();
  record('hlc', const HlcCodec(), a);
  record('context', const CausalContextCodec(), seen);
  record('dots', const DotSetCodec(), DotSet.from([b, a]));
  final x = MvRegister.single('one', a);
  final y = MvRegister.single('два', b);
  record('mv', const MvRegisterCodec(s), x.join(y));
  record(
    'lww',
    LwwRegisterCodec(s),
    LwwRegister.fromInner(x).join(LwwRegister.fromInner(y)),
  );
  record('gset', const GSetCodec(s), GSet.from(['\u{10000}', '\uE000', 'A']));
  final old = OrSet<String>.empty().add('x', a);
  final live = old.join(old.deltaRemoveOf('x')).join(OrSet.deltaAdd('x', b));
  record('orset', const OrSetCodec(s), live);
  record('pruned', const OrSetCodec(s), live.prune(DotSet.from([a, b])));
  final counter = PnCounter.empty().increment(a, 3).decrement(b, 2);
  record('counter', const PnCounterCodec(), counter);

  const flags = CrdtFieldType<OrSet<String>>('flags');
  const count = CrdtFieldType<PnCounter>('count');
  final registry = CrdtMapFieldCodec()
    ..register(flags, const OrSetCodec(s))
    ..register(count, const PnCounterCodec())
    ..register(count, const PnCounterCodec(), version: 3);
  final legacy = registry.decode({
    'v': 1,
    'type': 'count',
    'state': const PnCounterCodec().encode(counter),
  });
  record(
    'fields',
    CrdtMapCodec(keyCodec: const IntCodec(), valueCodec: registry),
    CrdtMap<int, CrdtMapField>.empty().put(7, flags.wrap(live)).put(11, legacy),
  );
  record('bool', const BoolCodec(), true);
  record('int', const IntCodec(), -9007199254740991);
  record('double', const DoubleCodec(), 1.234567890123456e-10);
  record('json', const JsonCodec<Object?>(), {
    '\uE000': ['\u0000\b\n\u000B', 1e-6, -0.0, 1.0, 1.25e-7, 1e100, 5e-324],
    '\u{10000}': [true, null, 2.5],
  });

  final tree = f.Fugue<String>();
  const codec = f.FugueCodec(s);
  final clock = f.LamportClock('A');
  tree.applyOps([
    for (final value in ['Ж', '界', 'я']) f.FugueOp.insert(100, value),
  ], clock);
  final remote = tree.clone();
  final replica = f.LamportClock('B')..observeAll(tree.dots);
  final delta = tree.applyOps([const f.FugueOp.removeAt(1)], clock);
  final peerDelta = remote.applyOps([const f.FugueOp.insert(1, '!')], replica);
  record('delta', codec, delta);
  record('peerDelta', codec, peerDelta);
  final merged = tree.join(peerDelta);
  record('fugue', codec, merged);
  const binary = f.FugueTextBinaryCodec();
  final bytes = binary.encode(merged);
  if (binary.decode(bytes) != merged)
    throw StateError('Fugue binary round trip');
  vectors['binary'] = bytes;
  stdout.writeln(const JsonEncoder.withIndent('  ').convert(vectors));
}
