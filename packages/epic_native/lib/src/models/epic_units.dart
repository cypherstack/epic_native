/// Constants for the unit of account.
abstract final class EpicUnits {
  /// Base units in one EPIC.
  static final BigInt baseUnitsPerEpic = BigInt.from(100000000);

  /// Decimal places of an EPIC amount.
  static const int decimals = 8;
}

/// Formats [baseUnits] as a decimal EPIC amount without rounding.
///
/// Trailing zeros are dropped, and so is the point when nothing follows it:
/// `150000000` gives `1.5`, `200000000` gives `2` and `1` gives
/// `0.00000001`.
String formatEpic(BigInt baseUnits) {
  final negative = baseUnits.isNegative;
  final digits = baseUnits.abs().toString().padLeft(
    EpicUnits.decimals + 1,
    '0',
  );
  final split = digits.length - EpicUnits.decimals;
  final whole = digits.substring(0, split);
  final fraction = digits.substring(split).replaceFirst(RegExp(r'0+$'), '');
  final text = fraction.isEmpty ? whole : '$whole.$fraction';
  return negative ? '-$text' : text;
}

final RegExp _epicAmount = RegExp(r'^(\d+)(?:\.(\d{1,8}))?$');

/// Parses a decimal EPIC amount such as `1`, `1.5` or `0.00000001` into
/// base units.
///
/// Surrounding white space is ignored. More than eight decimals, a sign, an
/// exponent or a separator other than the point throw a [FormatException],
/// because rounding an amount silently is never right.
BigInt parseEpic(String text) {
  final match = _epicAmount.firstMatch(text.trim());
  if (match == null) {
    throw FormatException('not an EPIC amount with at most 8 decimals', text);
  }
  final whole = BigInt.parse(match.group(1)!);
  final fraction = (match.group(2) ?? '').padRight(EpicUnits.decimals, '0');
  return whole * EpicUnits.baseUnitsPerEpic + BigInt.parse(fraction);
}
