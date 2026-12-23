// End-to-end test against a private EPIC chain (the node's usernet mode with
// its test miner) and an epic-wallet command line wallet that owns the mined
// coins and runs a foreign API listener. It exercises what the in-process
// chain tests cannot: the HTTP node client against a populated chain,
// payments the command line wallet starts and receives as slate files, and
// a send to its listener over HTTP.
//
// Skipped unless tool/regtest.sh runs it: test/regtest_support.dart lists
// the environment.
library;

import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import 'regtest_support.dart';
import 'support.dart';

void main() {
  final nodeUrl = regtestNodeUrl;
  final peerUrl = regtestPeerUrl;
  final skip = nodeUrl == null || peerUrl == null
      ? 'set EPIC_REGTEST_NODE_URL and EPIC_REGTEST_PEER_URL (see tool/regtest.sh)'
      : null;

  test(
    'scan, slate files both ways and an HTTP send on a private chain',
    () async {
      final info = await EpicWalletClient.testNodeConnection(
        nodeUrl: nodeUrl!,
        network: EpicNetwork.userTesting,
      );
      expect(info.height, greaterThan(10), reason: 'the test miner has run');

      final work = await makeTempDir();
      final wallet = await EpicWalletClient.create(
        config: EpicWalletConfig(
          walletDir: (await makeTempDir()).path,
          network: EpicNetwork.userTesting,
          nodeUrl: nodeUrl,
        ),
        password: 'regtest',
      );
      addTearDown(wallet.close);

      // A populated chain: the scan covers every mined block.
      var next = 1;
      while (true) {
        final scan = await wallet.scan(startHeight: next, blockCount: 1000);
        if (scan.scannedHeight >= scan.tipHeight) break;
        next = scan.scannedHeight;
      }
      expect((await wallet.getChainHeight()).height, greaterThan(10));

      // Receive 5 EPIC from the command line wallet: its slate, this
      // library's answer, finalized and posted by the command line.
      final offer = await cliSend(work, '5');
      final received = await wallet.receive(offer);
      await cliFinalize(work, received.slateJson);
      await waitFor(() async {
        final b = await wallet.getBalance(minimumConfirmations: 1);
        return b.amountCurrentlySpendable >= BigInt.from(5) * epic;
      });
      final incoming = (await wallet.getTransactions()).bySlateId(
        received.slateId,
      );
      expect(incoming?.type, EpicTxType.txReceived);
      expect(incoming?.confirmed, isTrue);
      expect(incoming?.confirmationHeight, isNotNull);

      // Send 1 EPIC to its listener over HTTP: sent, answered, finalized
      // and posted in the one call.
      final sent = await wallet.send(
        EpicSendArgs(amount: epic, minimumConfirmations: 1, message: 'http'),
        address: peerUrl!,
      );
      expect(sent.amount, epic);
      await waitFor(
        () async =>
            (await wallet.getTransactions())
                .bySlateId(sent.slateId)
                ?.confirmed ==
            true,
      );

      // Send half an EPIC as a slate file the command line receives.
      final init = await wallet.initSend(
        EpicSendArgs(
          amount: epic ~/ BigInt.two,
          minimumConfirmations: 1,
          message: 'as a file',
        ),
      );
      final answer = await cliReceive(work, init.slateJson);
      final finalized = await wallet.finalize(answer);
      expect(finalized.posted, isTrue);
      await waitFor(
        () async =>
            (await wallet.getTransactions())
                .bySlateId(init.slateId)
                ?.confirmed ==
            true,
      );

      final txs = await wallet.getTransactions();
      final sends = [sent.slateId, init.slateId].map(txs.bySlateId).toList();
      expect(sends.map((t) => t?.type), everyElement(EpicTxType.txSent));
      final fees = sends.fold(BigInt.zero, (sum, t) => sum + t!.fee!);
      final balance = await wallet.getBalance(minimumConfirmations: 1);
      expect(
        balance.total,
        BigInt.from(5) * epic - epic - epic ~/ BigInt.two - fees,
      );
      expect(balance.amountLocked, BigInt.zero);
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 15)),
  );
}
