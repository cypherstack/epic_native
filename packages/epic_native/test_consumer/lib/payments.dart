/// App code for the consumer gate: written against the interfaces that
/// epic_native re-exports, with no import of package:epic.
library;

import 'package:epic_native/epic_native.dart';

/// Pays [amount] from [sender] to [recipient] with a slate round trip and
/// broadcasts the result. The two slates stand for the files the two people
/// would pass to each other.
Future<EpicFinalizeResult> payBySlate({
  required EpicWalletApi sender,
  required EpicWalletApi recipient,
  required BigInt amount,
}) async {
  final offer = await sender.initSend(
    EpicSendArgs(amount: amount, minimumConfirmations: 1),
  );
  final answer = await recipient.receive(offer.slateJson);
  return sender.finalize(answer.slateJson);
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
