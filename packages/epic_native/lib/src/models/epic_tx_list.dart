import '../internal/json_helpers.dart';
import 'epic_tx_log_entry.dart';

/// The wallet's transaction log, from `getTransactions`.
final class EpicTxList {
  /// Creates a transaction list.
  const EpicTxList({
    required this.refreshedFromNode,
    required this.transactions,
  });

  /// Reads the native `epic_txs_get` document.
  factory EpicTxList.fromJson(Map<String, Object?> json) {
    final Object? txs = json['txs'];
    if (txs is! List<Object?>) {
      throw FormatException('"txs" is not an array', txs);
    }
    return EpicTxList(
      refreshedFromNode: readBool(
        json['refreshed_from_node'],
        'refreshed_from_node',
      ),
      transactions: List<EpicTxLogEntry>.unmodifiable(
        txs.map(
          (Object? item) => EpicTxLogEntry.fromJson(readObject(item, 'txs[]')),
        ),
      ),
    );
  }

  /// False when the node could not be reached and the stored history was
  /// returned instead.
  final bool refreshedFromNode;

  /// The entries in log order.
  final List<EpicTxLogEntry> transactions;

  /// The entry with the slate id [slateId], or null.
  EpicTxLogEntry? bySlateId(String slateId) {
    for (final entry in transactions) {
      if (entry.slateId == slateId) return entry;
    }
    return null;
  }

  @override
  bool operator ==(Object other) =>
      other is EpicTxList &&
      other.refreshedFromNode == refreshedFromNode &&
      listsEqual(other.transactions, transactions);

  @override
  int get hashCode =>
      Object.hash(refreshedFromNode, Object.hashAll(transactions));

  @override
  String toString() =>
      'EpicTxList(${transactions.length} entries, '
      'refreshedFromNode: $refreshedFromNode)';
}
