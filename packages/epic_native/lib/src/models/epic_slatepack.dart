import '../internal/json_helpers.dart';

/// A slate encoded as a Slatepack, the text one wallet's user gives to the
/// other's.
final class EpicSlatepack {
  /// Creates a Slatepack result.
  const EpicSlatepack({required this.armored, required this.isEncrypted});

  /// Reads the native `epic_slatepack_encode` document.
  factory EpicSlatepack.fromJson(Map<String, Object?> json) {
    return EpicSlatepack(
      armored: readString(json['slatepack'], 'slatepack'),
      isEncrypted: readBool(json['is_encrypted'], 'is_encrypted'),
    );
  }

  /// The text to give to the other party. A plain one starts with
  /// `BEGINSLATE_BIN.` and an encrypted one with `BEGINSLATEPACK.`.
  final String armored;

  /// Whether it was encrypted to a recipient.
  final bool isEncrypted;

  @override
  bool operator ==(Object other) =>
      other is EpicSlatepack &&
      other.armored == armored &&
      other.isEncrypted == isEncrypted;

  @override
  int get hashCode => Object.hash(armored, isEncrypted);

  @override
  String toString() => 'EpicSlatepack(isEncrypted: $isEncrypted)';
}

/// What step of a transaction a Slatepack carries.
enum EpicSlatepackContent {
  /// The sender's first slate, for the recipient to receive.
  sendInitial('SendInitial'),

  /// The recipient's answer, for the sender to finalize.
  sendResponse('SendResponse'),

  /// An invoice. This package does not process invoices.
  invoiceInitial('InvoiceInitial'),

  /// The answer to an invoice. This package does not process invoices.
  invoiceResponse('InvoiceResponse'),

  /// A finalized transaction.
  fullSlate('FullSlate'),

  /// A content this version of the package does not know.
  unknown('Unknown');

  const EpicSlatepackContent(this.wireName);

  /// The name the native library uses.
  final String wireName;

  /// The content for a native name; [unknown] for any other.
  static EpicSlatepackContent parse(String value) {
    for (final content in values) {
      if (content.wireName == value) return content;
    }
    return unknown;
  }
}

/// A decoded Slatepack. Amounts are in base units.
final class EpicSlatepackInfo {
  /// Creates a decoded Slatepack record.
  const EpicSlatepackInfo({
    required this.slateId,
    required this.amount,
    required this.fee,
    required this.content,
    required this.sender,
    required this.recipient,
    required this.isEncrypted,
    required this.slateJson,
  });

  /// Reads the native `epic_slatepack_decode` document.
  factory EpicSlatepackInfo.fromJson(Map<String, Object?> json) {
    return EpicSlatepackInfo(
      slateId: readString(json['slate_id'], 'slate_id'),
      amount: readBigInt(json['amount'], 'amount'),
      fee: readBigInt(json['fee'], 'fee'),
      content: EpicSlatepackContent.parse(
        readString(json['content'], 'content'),
      ),
      sender: readOptionalString(json['sender'], 'sender'),
      recipient: readOptionalString(json['recipient'], 'recipient'),
      isEncrypted: readBool(json['is_encrypted'], 'is_encrypted'),
      slateJson: readString(json['slate_json'], 'slate_json'),
    );
  }

  /// The slate UUID, lower case with hyphens.
  final String slateId;

  /// The amount being sent. 0 in a [EpicSlatepackContent.sendResponse],
  /// which does not carry it.
  final BigInt amount;

  /// The fee. 0 in a [EpicSlatepackContent.sendResponse], which does not
  /// carry it.
  final BigInt fee;

  /// The step the Slatepack carries.
  final EpicSlatepackContent content;

  /// The sender's Slatepack key as 64 hex characters, the recipient to
  /// encrypt an answer to. Null for a plain Slatepack.
  final String? sender;

  /// The key the Slatepack was encrypted to, as 64 hex characters. Null for
  /// a plain Slatepack.
  final String? recipient;

  /// Whether the Slatepack was encrypted.
  final bool isEncrypted;

  /// The slate as JSON, to pass to `receive` or `finalize`.
  final String slateJson;

  @override
  bool operator ==(Object other) =>
      other is EpicSlatepackInfo &&
      other.slateId == slateId &&
      other.amount == amount &&
      other.fee == fee &&
      other.content == content &&
      other.sender == sender &&
      other.recipient == recipient &&
      other.isEncrypted == isEncrypted &&
      other.slateJson == slateJson;

  @override
  int get hashCode => Object.hash(
    slateId,
    amount,
    fee,
    content,
    sender,
    recipient,
    isEncrypted,
    slateJson,
  );

  @override
  String toString() =>
      'EpicSlatepackInfo($slateId, ${content.name}, '
      'isEncrypted: $isEncrypted)';
}
