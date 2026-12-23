// ignore_for_file: avoid_print
import 'package:epic/epic.dart';

/// Reads a wallet's address and spendable balance through any backend, such
/// as epic_native's `EpicNativeBackend` or a fake in tests.
Future<void> describeWallet(
  EpicWalletBackend backend,
  EpicWalletConfig config,
  String password,
) async {
  final wallet = await backend.open(config: config, password: password);
  try {
    final address = await wallet.getAddress();
    final balance = await wallet.getBalance(refreshFromNode: false);
    print('Address: ${address.addressOn(EpicboxServer())}');
    print('Spendable: ${formatEpic(balance.amountCurrentlySpendable)} EPIC');
  } finally {
    await wallet.close();
  }
}

void main() {
  // Amounts are exact base units.
  final amount = parseEpic('1.5');
  print('$amount base units is ${formatEpic(amount)} EPIC');
}
