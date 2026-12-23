import '../internal/json_helpers.dart';

/// A slate as a wallet hands it out after a step of a send. Amounts are in
/// base units.
///
/// [slateJson] is what the other wallet takes: EPIC wallets exchange slates
/// as this JSON.
final class EpicSlate {
  /// Creates a slate result.
  const EpicSlate({
    required this.slateId,
    required this.amount,
    required this.fee,
    required this.commitId,
    required this.slateJson,
  });

  /// Reads the native slate document of `epic_tx_init_send`, `epic_tx_send`,
  /// `epic_tx_receive` and `epic_tx_finalize`.
  factory EpicSlate.fromJson(Map<String, Object?> json) {
    return EpicSlate(
      slateId: readString(json['slate_id'], 'slate_id'),
      amount: readBigInt(json['amount'], 'amount'),
      fee: readBigInt(json['fee'], 'fee'),
      commitId: readOptionalString(json['commit_id'], 'commit_id'),
      slateJson: readString(json['slate_json'], 'slate_json'),
    );
  }

  /// The slate UUID, lower case with hyphens. It names the transaction on
  /// both sides.
  final String slateId;

  /// The amount being sent.
  final BigInt amount;

  /// The fee.
  final BigInt fee;

  /// The commitment of the first output in the slate's transaction, as 66
  /// hex characters, or null when the transaction has no output yet.
  /// Outputs are kept in the order of their commitments, so once both
  /// sides have added theirs this can be either side's.
  final String? commitId;

  /// The slate as JSON.
  final String slateJson;

  @override
  bool operator ==(Object other) =>
      other is EpicSlate &&
      other.slateId == slateId &&
      other.amount == amount &&
      other.fee == fee &&
      other.commitId == commitId &&
      other.slateJson == slateJson;

  @override
  int get hashCode => Object.hash(slateId, amount, fee, commitId, slateJson);

  @override
  String toString() => 'EpicSlate($slateId, amount: $amount, fee: $fee)';
}
