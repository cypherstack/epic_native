/// App code for the consumer gate: written against the interfaces that
/// epic_native re-exports, with no import of package:epic.
library;

import 'package:epic_native/epic_native.dart';

/// Pays [amount] from [sender] to [recipient] with a Slatepack round trip
/// and broadcasts the result. The two Slatepacks stand for the texts the
/// two people would pass to each other.
Future<EpicFinalizeResult> payBySlatepack({
  required EpicWalletApi sender,
  required EpicWalletApi recipient,
  required BigInt amount,
}) async {
  final first = await sender.initSend(
    EpicSendArgs(amount: amount, minimumConfirmations: 1),
  );
  final outgoing = await sender.encodeSlatepack(first.slateJson);

  final offer = await recipient.decodeSlatepack(outgoing.armored);
  final answer = await recipient.receive(offer.slateJson);
  final incoming = await recipient.encodeSlatepack(answer.slateJson);

  final response = await sender.decodeSlatepack(incoming.armored);
  return sender.finalize(response.slateJson);
}

/// Whether [address] is a valid address for [network], checked without a
/// wallet.
bool isValidAddress(
  EpicWalletBackend backend,
  String address,
  EpicNetwork network,
) {
  try {
    backend.validateAddressSync(address, network);
    return true;
  } on EpicInvalidAddressException {
    return false;
  }
}
