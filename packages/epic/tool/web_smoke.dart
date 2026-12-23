// Compiled to JavaScript by the web-smoke stage of tool/ci.dart, which runs
// the output with node when it is installed. Both public libraries of
// package:epic are imported, so a dart:ffi import anywhere in them fails the
// compile; the stage checks lib/ for dart:io and dart:isolate separately,
// since those compile and only fail at run time.
//
//   dart compile js -o /tmp/web_smoke.js tool/web_smoke.dart && node /tmp/web_smoke.js
// ignore_for_file: avoid_print
import 'package:epic/codec.dart';
import 'package:epic/epic.dart';

void main() {
  final amount = parseEpic('1.5');
  final balance = EpicBalance.fromJson({
    'last_confirmed_height': 7,
    'minimum_confirmations': 10,
    'total': 2500000000,
    'amount_awaiting_finalization': 0,
    'amount_awaiting_confirmation': 0,
    'amount_immature': 1000000000,
    'amount_currently_spendable': 1500000000,
    'amount_locked': 0,
    'amount_reverted': 0,
    'refreshed_from_node': false,
  });
  final error = EpicException.fromJson(18, '{"code":18,"message":"busy"}');
  final checks = [
    formatEpic(amount) == '1.5',
    balance.amountCurrentlySpendable == amount,
    error is EpicWalletBusyException,
    EpicNetwork.floonet.value == 1,
    readBigInt('18446744073709551615', 'max') ==
        BigInt.parse('18446744073709551615'),
  ];
  if (checks.contains(false)) throw StateError('web_smoke failed: $checks');
  print('web_smoke ok');
}
