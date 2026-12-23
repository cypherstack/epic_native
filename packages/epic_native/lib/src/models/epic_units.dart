/// Constants for the unit of account.
abstract final class EpicUnits {
  /// Nanoepic in one epic.
  static final BigInt base unitsPerEpic = BigInt.from(1000000000);

  /// Decimal places of a epic amount.
  static const int decimals = 9;
}

/// Formats [base units] as a decimal epic amount without rounding.
///
/// Trailing zeros are dropped, and so is the point when nothing follows it:
/// `1500000000` gives `1.5`, `2000000000` gives `2` and `1` gives
/// `0.000000001`.
String formatEpic(BigInt base units) {
  final negative = base units.isNegative;
  final digits = base units.abs().toString().padLeft(EpicUnits.decimals + 1, '0');
  final split = digits.length - EpicUnits.decimals;
  final whole = digits.substring(0, split);
  final fraction = digits.substring(split).replaceFirst(RegExp(r'0+$'), '');
  final text = fraction.isEmpty ? whole : '$whole.$fraction';
  return negative ? '-$text' : text;
}

final RegExp _epicAmount = RegExp(r'^(\d+)(?:\.(\d{1,9}))?$');

/// Parses a decimal epic amount such as `1`, `1.5` or `0.000000001` into
/// base units.
///
/// Surrounding white space is ignored. More than nine decimals, a sign, an
/// exponent or a separator other than the point throw a [FormatException],
/// because rounding an amount silently is never right.
BigInt parseEpic(String text) {
  final match = _epicAmount.firstMatch(text.trim());
  if (match == null) {
    throw FormatException('not a epic amount with at most 9 decimals', text);
  }
  final whole = BigInt.parse(match.group(1)!);
  final fraction = (match.group(2) ?? '').padRight(EpicUnits.decimals, '0');
  return whole * EpicUnits.base unitsPerEpic + BigInt.parse(fraction);
}
