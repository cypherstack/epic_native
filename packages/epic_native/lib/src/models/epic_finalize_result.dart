import '../internal/json_helpers.dart';
import 'epic_slate.dart';

/// The outcome of `finalize`.
final class EpicFinalizeResult {
  /// Creates a finalize result.
  const EpicFinalizeResult({required this.slate, required this.posted});

  /// Reads the native `epic_tx_finalize` document.
  factory EpicFinalizeResult.fromJson(Map<String, Object?> json) {
    return EpicFinalizeResult(
      slate: EpicSlate.fromJson(json),
      posted: readBool(json['posted'], 'posted'),
    );
  }

  /// The finalized slate, with the complete transaction.
  final EpicSlate slate;

  /// Whether the node took the transaction. When false the wallet has
  /// finalized the transaction and keeps its inputs locked, but nothing
  /// reached the chain: cancel the transaction to release them.
  final bool posted;

  @override
  bool operator ==(Object other) =>
      other is EpicFinalizeResult &&
      other.slate == slate &&
      other.posted == posted;

  @override
  int get hashCode => Object.hash(slate, posted);

  @override
  String toString() => 'EpicFinalizeResult(${slate.slateId}, posted: $posted)';
}
