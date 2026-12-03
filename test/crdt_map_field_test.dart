// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
//
// SPDX-License-Identifier: MIT

import 'dart:convert' show jsonDecode, jsonEncode, utf8;

import 'package:convergent/convergent.dart';
import 'package:convergent/fugue.dart' as fg;
import 'package:test/test.dart';

typedef _Document = CrdtMap<String, CrdtMapField>;
typedef _Tag = ({String id});

const _tags = CrdtFieldType<OrSet<_Tag>>('or-set/example.tag');
const _text = CrdtFieldType<fg.Fugue<String>>('text');
const _nested = CrdtFieldType<_Document>('map/string');

final class _TagCodec implements Codec<_Tag> {
  const _TagCodec();
  @override
  String encode(_Tag tag) => tag.id;
  @override
  _Tag decode(Object? json) => (id: const StringCodec().decode(json));
}

final class _TagCodecV2 implements Codec<_Tag> {
  const _TagCodecV2();
  @override
  Object? encode(_Tag tag) => {'id': tag.id};
  @override
  _Tag decode(Object? json) => switch (json) {
    {'id': final String id} => (id: id),
    _ => throw const FormatException('Expected an object with a tag id'),
  };
}

const _tagSetCodec = OrSetCodec<_Tag>(_TagCodec());
const _textCodec = fg.FugueCodec<String>(StringCodec());

Codec<_Document> _documentCodec() {
  final fields = CrdtMapFieldCodec()
    ..register(_text, _textCodec)
    ..register(_tags, _tagSetCodec);
  final documents = CrdtMapCodec<String, CrdtMapField>(
    keyCodec: const StringCodec(),
    valueCodec: fields,
  );
  fields.register(_nested, documents);
  return documents;
}

_Document _edit(String replica) {
  final body = fg.Fugue<String>()..insert(0, replica, fg.Dot(1, replica));
  final tags = OrSet<_Tag>.empty().add((id: replica), Hlc(1, 0, replica));
  return _Document.empty()
      .put('body', _text.wrap(body))
      .put(
        'metadata',
        _nested.wrap(_Document.empty().put('tags', _tags.wrap(tags))),
      );
}

void main() {
  test('independent readers recover nested field types and converge', () {
    final writer = _documentCodec();
    final reader = _documentCodec();
    final a = _edit('A');
    final b = _edit('B');
    final c = _edit('C');
    final received = reader.decode(jsonDecode(jsonEncode(writer.encode(a))));
    expect(received, a);
    expect(received.hashCode, a.hashCode);
    expect(received.join(received), a);
    expect(received.join(b), b.join(received));
    expect(a.join(b).join(c), a.join(b.join(c)));
    final merged = received.join(b).join(c);
    expect(
      _text.read(merged['body']!).values,
      unorderedEquals(['A', 'B', 'C']),
    );
    final metadata = _nested.read(merged['metadata']!);
    expect(_tags.read(metadata['tags']!).values, {
      (id: 'A'),
      (id: 'B'),
      (id: 'C'),
    });
  });

  test(
    'a nested document has the same bytes across merge and replay order',
    () {
      final codec = _documentCodec();
      final a = _edit('A');
      final b = _edit('B');
      final c = _edit('C').put('labels', a['metadata']!);
      final expected = a.join(b).join(c);
      final bytes = codec.encodeCanonicalBytes(expected);
      final read = _documentCodec().decode(jsonDecode(utf8.decode(bytes)));
      expect(read, expected);
      for (final state in [
        c.join(b.join(a)),
        b.join(c).join(a),
        read.join(b).join(c),
      ]) {
        expect(codec.encodeCanonicalBytes(state), bytes);
      }
      expect(
        _text.read(read['body']!).values,
        _text.read(expected['body']!).values,
      );
    },
  );

  test('composed payload codec preserves observed removals', () {
    final fields = CrdtMapFieldCodec()..register(_tags, _tagSetCodec);
    final tag = (id: 'archived');
    final stale = OrSet<_Tag>.empty().add(tag, const Hlc(1, 0, 'A'));
    final removed = _tags.wrap(stale.remove(tag));
    final encoded = fields.encode(removed);
    expect(encoded, {
      'type': _tags.id,
      'v': 1,
      'state': _tagSetCodec.encode(stale.remove(tag)),
    });
    final received = fields.decode(jsonDecode(jsonEncode(encoded)));
    expect(_tags.read(received.join(_tags.wrap(stale))).values, isEmpty);
    expect(removed.join(removed.empty), removed);
  });

  test('field type stays the same across registered encoding versions', () {
    final legacy = CrdtMapFieldCodec()..register(_tags, _tagSetCodec);
    const newCodec = OrSetCodec<_Tag>(_TagCodecV2());
    final current = CrdtMapFieldCodec()
      ..register(_tags, newCodec, version: 2)
      ..register(_tags, _tagSetCodec);
    final state = OrSet<_Tag>.empty().add((id: 'tag'), const Hlc(1, 0, 'A'));
    final field = _tags.wrap(state);
    final old = current.decode(legacy.encode(field));
    final encoded = current.encode(old.join(field));
    expect(encoded, {
      'type': _tags.id,
      'v': 2,
      'state': newCodec.encode(state),
    });
    expect(current.decode(encoded), old);
    expect(
      () => legacy.decode(encoded),
      throwsA(
        isA<UnsupportedCrdtFieldFormat>()
            .having((e) => e.typeId, 'type', _tags.id)
            .having((e) => e.version, 'version', 2),
      ),
    );
  });

  test(
    'mismatches report the map path and both types before returning a map',
    () {
      final initial = _edit('A');
      final badField = _text.wrap(fg.Fugue<String>());
      final metadata = _nested.read(initial['metadata']!);
      final changed = _Document.empty().put(
        'metadata',
        _nested.wrap(_Document.empty().put('tags', badField)),
      );
      final mismatch = isA<CrdtFieldTypeMismatch>()
          .having((e) => e.expectedTypeId, 'existing', _tags.id)
          .having((e) => e.actualTypeId, 'incoming', _text.id);
      expect(
        () => metadata.put('tags', badField),
        throwsA(mismatch.having((e) => e.path, 'path', ['tags'])),
      );
      final nestedMismatch = throwsA(
        mismatch.having((e) => e.path, 'path', ['metadata', 'tags']),
      );
      expect(() => initial.join(changed), nestedMismatch);
      expect(() => initial.deltaCompose(changed), nestedMismatch);
      expect(initial, _edit('A'));
      expect(() => _tags.read(badField), throwsA(mismatch));
    },
  );

  test(
    'identifiers distinguish equal Dart state types and exact payload types',
    () {
      const first = CrdtFieldType<GSet<int>>('first');
      const second = CrdtFieldType<GSet<int>>('second');
      const wider = CrdtFieldType<GSet<num>>('first');
      final field = first.wrap(GSet<int>.from([1]));
      expect(() => second.read(field), throwsA(isA<CrdtFieldTypeMismatch>()));
      final broad = wider.wrap(GSet<num>.from([1]));
      expect(() => broad.join(field), throwsA(isA<CrdtFieldTypeMismatch>()));
      expect(() => field.join(broad), throwsA(isA<CrdtFieldTypeMismatch>()));
      expect(field == broad, isFalse);
      final codec = CrdtMapFieldCodec()
        ..register(first, const GSetCodec<int>(IntCodec()));
      expect(() => codec.encode(broad), throwsA(isA<CrdtFieldTypeMismatch>()));
      expect(
        () => codec.encode(second.wrap(GSet<int>.empty())),
        throwsStateError,
      );
    },
  );

  test('rejects duplicate, invalid and incompatible codec registrations', () {
    final fields = CrdtMapFieldCodec()..register(_text, _textCodec);
    expect(() => fields.register(_text, _textCodec), throwsArgumentError);
    expect(
      () => fields.register(_text, _textCodec, version: 0),
      throwsArgumentError,
    );
    expect(
      () => fields.register(
        const CrdtFieldType<OrSet<_Tag>>('text'),
        _tagSetCodec,
        version: 2,
      ),
      throwsArgumentError,
    );
    expect(
      () => fields.register(const CrdtFieldType<OrSet<_Tag>>(''), _tagSetCodec),
      throwsArgumentError,
    );
    final field = _text.wrap(fg.Fugue<String>());
    expect(fields.decode(fields.encode(field)), field);
  });

  test('unknown field format is distinct from a malformed envelope', () {
    final fields = CrdtMapFieldCodec();
    expect(
      () => fields.decode({'type': 'future', 'v': 3, 'state': null}),
      throwsA(
        isA<UnsupportedCrdtFieldFormat>()
            .having((e) => e.typeId, 'type', 'future')
            .having((e) => e.version, 'version', 3),
      ),
    );
    for (final encoded in <Object?>[
      null,
      {},
      {'type': 'future', 'v': 1},
      {'type': '', 'v': 1, 'state': null},
      {'type': 'text', 'v': '1', 'state': null},
      {'type': 'text', 'v': 0, 'state': null},
    ]) {
      expect(
        () => fields.decode(encoded),
        throwsA(
          allOf(
            isA<FormatException>(),
            isNot(isA<UnsupportedCrdtFieldFormat>()),
          ),
        ),
      );
    }
  });

  test('field delta composition delegates to the concrete delta operation', () {
    const sample = CrdtFieldType<_DeltaProbe>('probe');
    final delta = _Document.deltaPut(
      'sample',
      sample.wrap(const _DeltaProbe(1)),
    );
    expect(sample.read(delta.join(delta)['sample']!).value, 1);
    expect(sample.read(delta.deltaCompose(delta)['sample']!).value, 2);
  });
}

final class _DeltaProbe implements Crdt<_DeltaProbe> {
  const _DeltaProbe(this.value);
  final int value;

  @override
  _DeltaProbe get empty => const _DeltaProbe(0);
  @override
  _DeltaProbe join(_DeltaProbe other) => value >= other.value ? this : other;
  @override
  _DeltaProbe deltaCompose(_DeltaProbe other) =>
      _DeltaProbe(value + other.value);
}
