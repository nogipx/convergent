// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
//
// SPDX-License-Identifier: MIT

import 'crdt.dart';

/// A CRDT in a heterogeneous map. Every replica must agree on the field type
/// at a given key. The CRDT laws apply to fields of that type.
///
/// Use [CrdtFieldType.wrap] to create a field and [CrdtFieldType.read] to
/// recover its concrete state.
sealed class CrdtMapField implements Crdt<CrdtMapField> {
  const CrdtMapField._();

  /// Stable identifier of the CRDT and its payload type.
  String get typeId;

  Type get _stateType;
}

/// Associates a wire identifier with a concrete CRDT, including its payload
/// type. For example, an observed-remove set of tags can use `or-set/tag`.
final class CrdtFieldType<T extends Crdt<T>> {
  /// Declares the type shared by writers and readers of a field.
  const CrdtFieldType(this.id);

  /// Stable identifier, independent of codec version and Dart class name.
  final String id;

  /// Wraps a state for use as a map value.
  CrdtMapField wrap(T value) => _TypedField<T>(this, value);

  /// Returns the typed state or throws [CrdtFieldTypeMismatch].
  T read(CrdtMapField field) {
    if (field.typeId == id &&
        field._stateType == T &&
        field is _TypedField<T>) {
      return field.value;
    }
    throw CrdtFieldTypeMismatch._(id, field.typeId, T, field._stateType);
  }
}

final class _TypedField<T extends Crdt<T>> extends CrdtMapField {
  const _TypedField(this.type, this.value) : super._();

  final CrdtFieldType<T> type;
  final T value;

  @override
  String get typeId => type.id;

  @override
  Type get _stateType => T;

  @override
  CrdtMapField get empty => type.wrap(value.empty);

  @override
  CrdtMapField join(CrdtMapField other) =>
      type.wrap(value.join(type.read(other)));

  @override
  CrdtMapField deltaCompose(CrdtMapField other) =>
      type.wrap(value.deltaCompose(type.read(other)));

  @override
  bool operator ==(Object other) =>
      other is _TypedField<T> &&
      other._stateType == T &&
      other.typeId == typeId &&
      other.value == value;

  @override
  int get hashCode => Object.hash(typeId, T, value);
}

/// Two incompatible CRDTs were used for the same field.
final class CrdtFieldTypeMismatch implements Exception {
  const CrdtFieldTypeMismatch._(
    this.expectedTypeId,
    this.actualTypeId,
    this.expectedStateType,
    this.actualStateType, [
    this.path = const [],
  ]);

  /// Type already present or requested by the reader.
  final String expectedTypeId;

  /// Type supplied by the other value.
  final String actualTypeId;

  /// Expected Dart state type, useful when a wire identifier was reused.
  final Type expectedStateType;

  /// Actual Dart state type.
  final Type actualStateType;

  /// Enclosing map keys from the outermost map to the conflicting field.
  final List<Object?> path;

  /// Adds the enclosing map key to the diagnostic.
  CrdtFieldTypeMismatch atKey(Object? key) => CrdtFieldTypeMismatch._(
    expectedTypeId,
    actualTypeId,
    expectedStateType,
    actualStateType,
    List.unmodifiable([key, ...path]),
  );

  @override
  String toString() {
    final location = path.isEmpty ? '' : ' at $path';
    return 'CrdtFieldTypeMismatch$location: expected $expectedTypeId '
        '($expectedStateType), got $actualTypeId ($actualStateType)';
  }
}
