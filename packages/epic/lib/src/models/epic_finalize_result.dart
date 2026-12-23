import '../internal/json_helpers.dart';
import 'epic_slate.dart';

/// The outcome of `finalize`.
final class EpicFinalizeResult {
  /// Creates a finalize result.
  const EpicFinalizeResult({
    required this.slate,
    required this.posted,
    this.postError,
  });

  /// Reads the native `epic_tx_finalize` document.
  factory EpicFinalizeResult.fromJson(Map<String, Object?> json) {
    return EpicFinalizeResult(
      slate: EpicSlate.fromJson(json),
      posted: readBool(json['posted'], 'posted'),
      postError: readOptionalString(json['post_error'], 'post_error'),
    );
  }

  /// The finalized slate, with the complete transaction.
  final EpicSlate slate;

  /// Whether the node took the transaction. When false the wallet has
  /// finalized it all the same, and [postError] says why it was not taken.
  final bool posted;

  /// What the node answered when it did not take the transaction, null when
  /// it was posted.
  final String? postError;

  @override
  bool operator ==(Object other) =>
      other is EpicFinalizeResult &&
      other.slate == slate &&
      other.posted == posted &&
      other.postError == postError;

  @override
  int get hashCode => Object.hash(slate, posted, postError);

  @override
  String toString() => 'EpicFinalizeResult(${slate.slateId}, posted: $posted)';
}
