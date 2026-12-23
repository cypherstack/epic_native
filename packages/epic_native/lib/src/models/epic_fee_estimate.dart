import '../internal/json_helpers.dart';

/// The fee a send would pay, from `estimateFee`. Amounts are in base units.
final class EpicFeeEstimate {
  /// Creates a fee estimate.
  const EpicFeeEstimate({
    required this.fee,
    required this.amount,
    required this.total,
  });

  /// Reads the native `epic_tx_estimate_fee` document.
  factory EpicFeeEstimate.fromJson(Map<String, Object?> json) {
    return EpicFeeEstimate(
      fee: readBigInt(json['fee'], 'fee'),
      amount: readBigInt(json['amount'], 'amount'),
      total: readBigInt(json['total'], 'total'),
    );
  }

  /// The fee.
  final BigInt fee;

  /// The amount that was asked about.
  final BigInt amount;

  /// The value of the outputs the send would spend. It is at least
  /// [amount] plus [fee]; what is above that comes back as change.
  final BigInt total;

  @override
  bool operator ==(Object other) =>
      other is EpicFeeEstimate &&
      other.fee == fee &&
      other.amount == amount &&
      other.total == total;

  @override
  int get hashCode => Object.hash(fee, amount, total);

  @override
  String toString() =>
      'EpicFeeEstimate(fee: $fee, amount: $amount, total: $total)';
}
