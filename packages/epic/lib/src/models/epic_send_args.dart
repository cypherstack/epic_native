import '../internal/json_helpers.dart';

/// Arguments of `initSend` and `send`.
///
/// The amount is in base units and must fit the native 64-bit argument;
/// [toJson] throws [ArgumentError] for one that does not.
final class EpicSendArgs {
  /// Creates send arguments.
  const EpicSendArgs({
    required this.amount,
    this.minimumConfirmations = 10,
    this.selectionStrategyIsAll = false,
    this.message,
  });

  /// The amount to send. Must be greater than 0. The fee comes on top.
  final BigInt amount;

  /// The confirmations an output needs to be spent. At least 1.
  final int minimumConfirmations;

  /// True spends all spendable outputs (up to 500), false only as many of the
  /// smallest as needed.
  final bool selectionStrategyIsAll;

  /// A note for the recipient. It travels in the slate and both wallets
  /// keep it with the transaction. Null for none; an empty note is kept
  /// as one.
  final String? message;

  /// The `args_json` of `epic_tx_init_send`, and of `epic_tx_send` once the
  /// address is added.
  Map<String, Object?> toJson() => <String, Object?>{
    'amount': amountToNative(amount),
    'min_confirms': requireU64(minimumConfirmations, 'minimumConfirmations'),
    'selection_strategy_is_all': selectionStrategyIsAll,
    'message': message,
  };

  @override
  bool operator ==(Object other) =>
      other is EpicSendArgs &&
      other.amount == amount &&
      other.minimumConfirmations == minimumConfirmations &&
      other.selectionStrategyIsAll == selectionStrategyIsAll &&
      other.message == message;

  @override
  int get hashCode => Object.hash(
    amount,
    minimumConfirmations,
    selectionStrategyIsAll,
    message,
  );

  @override
  String toString() =>
      'EpicSendArgs(amount: $amount, '
      'minimumConfirmations: $minimumConfirmations, '
      'selectionStrategyIsAll: $selectionStrategyIsAll)';
}
