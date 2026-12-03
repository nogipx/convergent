// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
//
// SPDX-License-Identifier: MIT

import 'dart:convert';

import '../decimal_integer.dart';

/// Orders an unordered CRDT collection by its encoded JSON keys.
/// Each sort key is rendered once, independently of the sort algorithm.
List<T> canonicalOrder<T>(List<T> values, {Object? Function(T)? keyOf}) {
  if (values.length < 2) return values;
  final keyed = [
    for (final value in values)
      (canonicalJson(keyOf == null ? value : keyOf(value)), value),
  ]..sort((a, b) => a.$1.compareTo(b.$1));
  return [for (final entry in keyed) entry.$2];
}

/// Compact JSON with object members in UTF-16 code unit order.
String canonicalJson(Object? value) {
  final out = StringBuffer();
  _writeJson(out, value);
  return out.toString();
}

void _writeJson(StringBuffer out, Object? value) {
  switch (value) {
    case Map<Object?, Object?>():
      final keys = value.keys.cast<String>().toList()..sort();
      out.write('{');
      for (var i = 0; i < keys.length; i++) {
        if (i > 0) out.write(',');
        final key = keys[i];
        out
          ..write(jsonEncode(key))
          ..write(':');
        _writeJson(out, value[key]);
      }
      out.write('}');
    case List<Object?>():
      out.write('[');
      for (var i = 0; i < value.length; i++) {
        if (i > 0) out.write(',');
        _writeJson(out, value[i]);
      }
      out.write(']');
    case num():
      if (!value.isFinite) throw JsonUnsupportedObjectError(value);
      if (value is int || value == value.truncateToDouble()) {
        out.write(decimalInteger(value));
      } else {
        out.write(value.toString());
      }
    case String() || bool() || null:
      out.write(jsonEncode(value));
    default:
      throw JsonUnsupportedObjectError(value);
  }
}
