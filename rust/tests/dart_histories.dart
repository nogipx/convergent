// Live oracle for tests/differential.rs, using the repository's locked package.
import 'dart:convert' show jsonEncode, utf8;
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:convergent/convergent.dart';
import 'package:convergent/fugue.dart' as f;

void main() {
  const codec = f.FugueCodec(StringCodec());
  const binary = f.FugueTextBinaryCodec();
  for (var seed = 0; seed < 32; seed++) {
    final rng = Random(seed);
    final replicas = List.generate(3, (_) => f.Fugue<String>());
    final clocks = List.generate(3, (i) => f.LamportClock('node-$i'));
    final deltas = <f.Fugue<String>>[];
    for (var step = 0; step < 64; step++) {
      final author = rng.nextInt(3);
      final tree = replicas[author];
      final args = <String, Object>{
        'seed': seed,
        'step': step,
        'author': author,
      };
      if (deltas.isNotEmpty && rng.nextInt(3) == 0) {
        final index = rng.nextInt(deltas.length);
        final incoming = deltas[index];
        args['deliver'] = index;
        tree.merge(incoming);
        clocks[author].observeAll(incoming.dots);
      } else {
        final ops = <f.FugueOp<String>>[];
        final inputs = <List<Object>>[];
        final count = 1 + rng.nextInt(4);
        for (var i = 0; i < count; i++) {
          final at = rng.nextInt(tree.length + 4) - 1;
          if (rng.nextInt(4) == 0) {
            ops.add(f.FugueOp.removeAt(at));
            inputs.add([at]);
          } else {
            final value = ['a', 'Д', '界', '\u{10000}'][rng.nextInt(4)];
            ops.add(f.FugueOp.insert(at, value));
            inputs.add([at, value]);
          }
        }
        args['ops'] = inputs;
        final delta = tree.applyOps(ops, clocks[author]);
        deltas.add(delta);
        args['delta'] = codec.encode(delta)!;
      }
      args['state'] = codec.encode(tree)!;
      args['text'] = tree.values.join();
      args['bytes'] = binary.encode(tree);
      stdout.writeln(jsonEncode(args));
    }
  }
  // Compare exact float bit patterns, including halfway cases for shortest decimals.
  final rng = Random(507);
  final bytes = ByteData(8);
  for (var i = 0; i < 8192; i++) {
    bytes.setUint32(0, rng.nextInt(1 << 32));
    bytes.setUint32(4, rng.nextInt(1 << 32));
    final n = bytes.getFloat64(0);
    if (n.isFinite) {
      stdout.writeln(
        jsonEncode({
          'bits': bytes.buffer.asUint8List(),
          'number': utf8.decode(const DoubleCodec().encodeCanonicalBytes(n)),
        }),
      );
    }
  }
}
