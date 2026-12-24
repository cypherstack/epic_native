import 'dart:convert';

import '../internal/json_helpers.dart';

/// The kind of a transaction log entry.
enum EpicTxType {
  /// A confirmed coinbase reward.
  confirmedCoinbase('ConfirmedCoinbase'),

  /// A received transaction.
  txReceived('TxReceived'),

  /// A sent transaction that is on the chain. Before the wallet has seen
  /// it there it is [txSentCreated] or [txSentMempool].
  txSent('TxSent'),

  /// A received transaction that was cancelled.
  txReceivedCancelled('TxReceivedCancelled'),

  /// A sent transaction that was cancelled.
  txSentCancelled('TxSentCancelled'),

  /// A send whose slate was made and that the wallet has not seen on the
  /// chain or in the node's pool.
  txSentCreated('TxSentCreated'),

  /// A send the wallet's Epicbox listener finalized, posted and then saw in
  /// the node's pool.
  txSentMempool('TxSentMempool'),

  /// A received transaction seen in the node's pool.
  txReceivedMempool('TxReceivedMempool'),

  /// A type this version of the package does not know.
  unknown('Unknown');

  const EpicTxType(this.wireName);

  /// The name the native library uses.
  final String wireName;

  /// The type for a native name; [unknown] for any other.
  static EpicTxType parse(String value) {
    for (final type in values) {
      if (type.wireName == value) return type;
    }
    return unknown;
  }

  /// Whether this is one of the two cancelled types.
  bool get isCancelled =>
      this == txSentCancelled || this == txReceivedCancelled;

  /// Whether this is one of the types of a send that was not cancelled.
  bool get isSent =>
      this == txSent || this == txSentCreated || this == txSentMempool;

  /// Whether this is one of the types of a receive that was not cancelled.
  bool get isReceived => this == txReceived || this == txReceivedMempool;
}

/// What one participant of a transaction signed into its slate.
final class EpicTxMessage {
  /// Creates a participant message.
  const EpicTxMessage({
    required this.id,
    required this.publicKey,
    required this.message,
    required this.messageSig,
  });

  /// Reads one entry of a log entry's `messages`.
  factory EpicTxMessage.fromJson(Map<String, Object?> json) {
    return EpicTxMessage(
      // libwallet writes the participant id as a string.
      id: json['id'].toString(),
      publicKey: readString(json['public_key'], 'public_key'),
      message: readOptionalString(json['message'], 'message'),
      messageSig: readOptionalString(json['message_sig'], 'message_sig'),
    );
  }

  /// The participant: `0` is the sender, `1` the recipient.
  final String id;

  /// The participant's public excess, hex.
  final String publicKey;

  /// The note, or null when the participant gave none.
  final String? message;

  /// The participant's signature of [message], hex, or null without one.
  final String? messageSig;

  @override
  bool operator ==(Object other) =>
      other is EpicTxMessage &&
      other.id == id &&
      other.publicKey == publicKey &&
      other.message == message &&
      other.messageSig == messageSig;

  @override
  int get hashCode => Object.hash(id, publicKey, message, messageSig);

  @override
  String toString() => 'EpicTxMessage(id: $id, message: $message)';
}

/// One entry of the wallet's transaction log. Amounts are in base units.
final class EpicTxLogEntry {
  /// Creates a log entry.
  const EpicTxLogEntry({
    required this.id,
    required this.parentKeyId,
    required this.slateId,
    required this.type,
    required this.address,
    required this.creationTime,
    required this.confirmationTime,
    this.creationTimestamp,
    this.confirmationTimestamp,
    required this.confirmed,
    required this.confirmationHeight,
    required this.numInputs,
    required this.numOutputs,
    required this.amountCredited,
    required this.amountDebited,
    required this.fee,
    required this.ttlCutoffHeight,
    required this.messages,
    required this.storedTx,
    required this.kernelExcess,
    required this.kernelLookupMinHeight,
    required this.paymentProofJson,
  });

  /// Reads one entry of the native `epic_txs_get` document.
  factory EpicTxLogEntry.fromJson(Map<String, Object?> json) {
    final Object? messages = json['messages'];
    return EpicTxLogEntry(
      id: readInt(json['id'], 'id'),
      parentKeyId: readString(json['parent_key_id'], 'parent_key_id'),
      slateId: readOptionalString(json['slate_id'], 'slate_id'),
      type: EpicTxType.parse(readString(json['type'], 'type')),
      address: readOptionalString(json['address'], 'address'),
      creationTime: readDateTime(json['creation_ts'], 'creation_ts'),
      creationTimestamp: readString(json['creation_ts'], 'creation_ts'),
      confirmationTimestamp: readOptionalString(
        json['confirmation_ts'],
        'confirmation_ts',
      ),
      confirmationTime: readOptionalDateTime(
        json['confirmation_ts'],
        'confirmation_ts',
      ),
      confirmed: readBool(json['confirmed'], 'confirmed'),
      confirmationHeight: readOptionalInt(
        json['confirmation_height'],
        'confirmation_height',
      ),
      numInputs: readInt(json['num_inputs'], 'num_inputs'),
      numOutputs: readInt(json['num_outputs'], 'num_outputs'),
      amountCredited: readBigInt(json['amount_credited'], 'amount_credited'),
      amountDebited: readBigInt(json['amount_debited'], 'amount_debited'),
      fee: readOptionalBigInt(json['fee'], 'fee'),
      ttlCutoffHeight: readOptionalInt(
        json['ttl_cutoff_height'],
        'ttl_cutoff_height',
      ),
      messages: messages == null
          ? null
          : List<EpicTxMessage>.unmodifiable(
              _readList(
                messages,
                'messages',
              ).map((m) => EpicTxMessage.fromJson(readObject(m, 'messages'))),
            ),
      storedTx: readOptionalString(json['stored_tx'], 'stored_tx'),
      kernelExcess: readOptionalString(json['kernel_excess'], 'kernel_excess'),
      kernelLookupMinHeight: readOptionalInt(
        json['kernel_lookup_min_height'],
        'kernel_lookup_min_height',
      ),
      paymentProofJson: json['payment_proof'] == null
          ? null
          : jsonEncode(json['payment_proof']),
    );
  }

  static List<Object?> _readList(Object? value, String key) {
    if (value is List<Object?>) return value;
    throw FormatException('"$key" is not a list', value);
  }

  /// The entry's id in this wallet's log.
  final int id;

  /// The account the entry belongs to, as a hex key identifier.
  final String parentKeyId;

  /// The slate UUID, or null for a coinbase.
  final String? slateId;

  /// The kind of entry.
  final EpicTxType type;

  /// The Epicbox address the transaction went to or came from, as the
  /// wallet recorded it. Null when it recorded none: a coinbase, and a
  /// transaction whose slates did not travel over Epicbox.
  final String? address;

  /// When the entry was created, UTC.
  final DateTime creationTime;

  /// When the wallet saw it confirmed, UTC, or null.
  final DateTime? confirmationTime;

  /// Original UTC text, which can have finer precision than [DateTime].
  final String? creationTimestamp;

  /// Original UTC confirmation text, when available.
  final String? confirmationTimestamp;

  /// Whether the transaction is on the chain.
  final bool confirmed;

  /// The chain height at which the wallet saw the transaction confirmed,
  /// or null.
  final int? confirmationHeight;

  /// How many of the wallet's outputs the transaction spends.
  final int numInputs;

  /// How many outputs the transaction gives the wallet.
  final int numOutputs;

  /// What the wallet gets: the amount received, or the change of a send.
  final BigInt amountCredited;

  /// The value of the wallet's outputs the transaction spends.
  final BigInt amountDebited;

  /// The fee, or null where the wallet does not know it (a receive).
  final BigInt? fee;

  /// The height after which the transaction can no longer be completed,
  /// or null without one.
  final int? ttlCutoffHeight;

  /// What the participants signed into the slate, sender first as the
  /// wallet stored them. Null for an entry without any, such as a coinbase.
  final List<EpicTxMessage>? messages;

  /// The name of the file the wallet keeps the transaction in, or null.
  final String? storedTx;

  /// The transaction's kernel excess as 66 hex characters, or null.
  final String? kernelExcess;

  /// The height from which the wallet looks for the kernel, or null.
  final int? kernelLookupMinHeight;

  /// The payment proof the wallet stored with the transaction, as JSON, or
  /// null without one.
  final String? paymentProofJson;

  /// What this entry changed in the balance, in base units: credited minus
  /// debited. Negative for a send.
  BigInt get netAmount => amountCredited - amountDebited;

  @override
  bool operator ==(Object other) =>
      other is EpicTxLogEntry &&
      other.id == id &&
      other.parentKeyId == parentKeyId &&
      other.slateId == slateId &&
      other.type == type &&
      other.address == address &&
      other.creationTime == creationTime &&
      other.confirmationTime == confirmationTime &&
      other.creationTimestamp == creationTimestamp &&
      other.confirmationTimestamp == confirmationTimestamp &&
      other.confirmed == confirmed &&
      other.confirmationHeight == confirmationHeight &&
      other.numInputs == numInputs &&
      other.numOutputs == numOutputs &&
      other.amountCredited == amountCredited &&
      other.amountDebited == amountDebited &&
      other.fee == fee &&
      other.ttlCutoffHeight == ttlCutoffHeight &&
      _sameMessages(other.messages, messages) &&
      other.storedTx == storedTx &&
      other.kernelExcess == kernelExcess &&
      other.kernelLookupMinHeight == kernelLookupMinHeight &&
      other.paymentProofJson == paymentProofJson;

  static bool _sameMessages(List<EpicTxMessage>? a, List<EpicTxMessage>? b) {
    if (a == null || b == null) return a == b;
    return listsEqual(a, b);
  }

  @override
  int get hashCode => Object.hash(
    id,
    parentKeyId,
    slateId,
    type,
    address,
    Object.hash(creationTime, creationTimestamp),
    Object.hash(confirmationTime, confirmationTimestamp),
    confirmed,
    confirmationHeight,
    numInputs,
    numOutputs,
    amountCredited,
    amountDebited,
    fee,
    ttlCutoffHeight,
    messages == null ? null : Object.hashAll(messages!),
    storedTx,
    kernelExcess,
    kernelLookupMinHeight,
    paymentProofJson,
  );

  @override
  String toString() =>
      'EpicTxLogEntry(id: $id, type: ${type.name}, slateId: $slateId, '
      'confirmed: $confirmed)';
}
