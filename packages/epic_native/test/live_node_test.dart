// Smoke test against a running EPIC node over HTTP: the node client path
// that the in-process chain tests do not exercise. Skipped unless
// EPIC_NODE_URL names a reachable node's foreign API base URL, for example
//
//   EPIC_NODE_URL=http://127.0.0.1:13413 dart test test/live_node_test.dart
//
// EPIC_NODE_NETWORK selects the wallet network (floonet by default; mainnet
// is allowed only for reading the tip and scanning an empty wallet). Run
// the file alone: a process holds wallets of one network at a time, and the
// other tests use the automated testing network.
library;

import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import 'support.dart';

void main() {
  final nodeUrl = Platform.environment['EPIC_NODE_URL'];
  final network = Platform.environment['EPIC_NODE_NETWORK'] == 'mainnet'
      ? EpicNetwork.mainnet
      : EpicNetwork.floonet;
  final skip = nodeUrl == null || nodeUrl.isEmpty
      ? 'set EPIC_NODE_URL to run the live node smoke test'
      : null;

  test(
    'tip, create, scan and balance against a live node',
    () async {
      final info = await EpicWalletClient.testNodeConnection(
        nodeUrl: nodeUrl!,
        network: network,
      );
      expect(info.nodeVersion, isNotEmpty);
      expect(info.height, greaterThanOrEqualTo(0));

      final dir = (await makeTempDir()).path;
      final config = EpicWalletConfig(
        walletDir: dir,
        network: network,
        nodeUrl: nodeUrl,
      );
      final wallet = await EpicWalletClient.create(
        config: config,
        password: 'live',
      );
      try {
        final tip = await wallet.getChainHeight();
        expect(tip.height, greaterThanOrEqualTo(info.height));

        final address = await wallet.getAddress();
        expect(address.publicKey, hasLength(52));

        // The last blocks only: an empty wallet has nothing to find, and
        // this is about the node client.
        final start = tip.height > 100 ? tip.height - 100 : 1;
        final scan = await wallet.scan(startHeight: start, blockCount: 200);
        expect(scan.tipHeight, greaterThanOrEqualTo(tip.height));
        expect(scan.scannedHeight, scan.tipHeight);

        final balance = await wallet.getBalance(minimumConfirmations: 1);
        expect(balance.refreshedFromNode, isTrue);
        expect(balance.total, BigInt.zero);
      } finally {
        await wallet.close();
      }

      final reopened = await EpicWalletClient.open(
        config: config,
        password: 'live',
      );
      await reopened.close();
      await EpicWalletClient.delete(walletDir: dir);
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 5)),
  );
}
