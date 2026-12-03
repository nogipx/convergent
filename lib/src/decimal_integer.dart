// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
//
// SPDX-License-Identifier: MIT

/// Exact decimal digits of an integer-valued number on both the VM and JS.
String decimalInteger(num value) {
  const maxSafeInt = 9007199254740991;
  if (value >= -maxSafeInt && value <= maxSafeInt) {
    return value.toInt().toString();
  }
  // JS may print a rounded mantissa or exponent even for an exact integer.
  return BigInt.from(value).toString();
}
