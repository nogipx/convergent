// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
//
// SPDX-License-Identifier: MIT

import '../crdt.dart';
import '../crdt_map_field.dart';
import 'codec.dart';

/// JSON codec for heterogeneous fields: `{"type": id, "v": version, "state": …}`.
///
/// Register state codecs on each peer before exchanging documents. For a
/// custom payload, supply the composed codec, e.g. `OrSetCodec<Tag>(TagCodec())`.
/// Map keys are independent of these registrations.
final class CrdtMapFieldCodec implements Codec<CrdtMapField> {
  final _types = <String, _FieldFormats>{};

  /// Registers a positive wire [version] of [type]. Encoding uses its highest
  /// registered version. Decoding selects the exact version in the envelope.
  /// Reusing an identifier for a different Dart type or registering the same
  /// pair twice is a configuration error.
  void register<T extends Crdt<T>>(
    CrdtFieldType<T> type,
    Codec<T> codec, {
    int version = 1,
  }) {
    if (type.id.isEmpty) throw ArgumentError.value(type.id, 'type.id');
    if (version < 1) throw ArgumentError.value(version, 'version');
    final formats = _types.putIfAbsent(type.id, () => _TypedFormats<T>(type));
    if (formats is! _TypedFormats<T> || formats.stateType != T) {
      throw ArgumentError(
        'Field type ${type.id} is registered for '
        '${formats.stateType}, got $T',
      );
    }
    formats.add(version, codec);
  }

  @override
  Object? encode(CrdtMapField value) {
    final formats = _types[value.typeId];
    if (formats == null) {
      throw StateError('No encoder registered for field type ${value.typeId}');
    }
    return formats.encode(value);
  }

  @override
  CrdtMapField decode(Object? json) {
    if (json case {
      'type': final String id,
      'v': final int version,
      'state': final Object? state,
    } when id.isNotEmpty && version > 0) {
      final formats = _types[id];
      if (formats == null) throw UnsupportedCrdtFieldFormat(id, version);
      return formats.decode(version, state);
    }
    throw const FormatException('Expected a CRDT field with type, v and state');
  }
}

/// The wire field names a type or version this codec has no decoder for.
final class UnsupportedCrdtFieldFormat extends FormatException {
  /// Identifies the decoder needed to read the field.
  UnsupportedCrdtFieldFormat(this.typeId, this.version)
    : super('No decoder registered for field type $typeId version $version');

  /// Wire type identifier.
  final String typeId;

  /// Wire codec version.
  final int version;
}

abstract interface class _FieldFormats {
  Type get stateType;
  Object? encode(CrdtMapField field);
  CrdtMapField decode(int version, Object? state);
}

final class _TypedFormats<T extends Crdt<T>> implements _FieldFormats {
  _TypedFormats(this.type);

  final CrdtFieldType<T> type;
  final _versions = <int, Codec<T>>{};
  int _latest = 0;

  @override
  Type get stateType => T;

  void add(int version, Codec<T> codec) {
    if (_versions.containsKey(version)) {
      throw ArgumentError(
        'Duplicate codec for field type ${type.id} '
        'version $version',
      );
    }
    _versions[version] = codec;
    if (version > _latest) _latest = version;
  }

  @override
  Object? encode(CrdtMapField field) => <String, Object?>{
    'type': type.id,
    'v': _latest,
    'state': _versions[_latest]!.encode(type.read(field)),
  };

  @override
  CrdtMapField decode(int version, Object? state) {
    final codec = _versions[version];
    if (codec == null) throw UnsupportedCrdtFieldFormat(type.id, version);
    return type.wrap(codec.decode(state));
  }
}
