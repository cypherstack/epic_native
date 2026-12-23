import '../internal/json_helpers.dart';

/// The result of checking a mnemonic phrase.
final class EpicMnemonicValidation {
  /// Creates a validation result.
  const EpicMnemonicValidation({required this.valid, required this.wordCount});

  /// Reads the native `epic_mnemonic_validate` document.
  factory EpicMnemonicValidation.fromJson(Map<String, Object?> json) {
    return EpicMnemonicValidation(
      valid: readBool(json['valid'], 'valid'),
      wordCount: readInt(json['word_count'], 'word_count'),
    );
  }

  /// Whether every word is on the BIP39 English list, the checksum matches
  /// and the length is allowed. A bad phrase is a result, not an error.
  final bool valid;

  /// The number of whitespace-separated words, valid or not.
  final int wordCount;

  @override
  bool operator ==(Object other) =>
      other is EpicMnemonicValidation &&
      other.valid == valid &&
      other.wordCount == wordCount;

  @override
  int get hashCode => Object.hash(valid, wordCount);

  @override
  String toString() =>
      'EpicMnemonicValidation(valid: $valid, wordCount: $wordCount)';
}
