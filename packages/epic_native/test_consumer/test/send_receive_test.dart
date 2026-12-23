import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:epic_native_test_consumer/payments.dart';
import 'package:test/test.dart';

void main() {
  test('send, receive and finalize through EpicWalletApi', () async {
    final root = await Directory.systemTemp.createTemp('epic_consumer_');
    addTearDown(() => root.delete(recursive: true));
    final chainDir = Directory('${root.path}/chain')..createSync();

    // The harness is native-only and hands out the concrete client; mining
    // needs it. Everything else goes through EpicWalletApi.
    Future<EpicWalletClient> wallet(String id) async {
      final dir = Directory('${root.path}/$id')..createSync();
      final created = await EpicTestChain.createWallet(
        chainDir: chainDir.path,
        walletDir: dir.path,
        clientId: id,
        password: 'pw',
      );
      addTearDown(created.close);
      return created;
    }

    final miner = await wallet('alice');
    final EpicWalletApi alice = miner;
    final EpicWalletApi bob = await wallet('bob');
    await EpicTestChain.mineBlocks(miner, 5);

    const EpicWalletBackend backend = EpicNativeBackend();
    final bobAddress = (await bob.getAddress()).addressOn(EpicboxServer());
    expect(
      isValidAddress(backend, bobAddress, EpicNetwork.automatedTesting),
      isTrue,
    );
    expect(
      isValidAddress(backend, 'nope', EpicNetwork.automatedTesting),
      isFalse,
    );

    final amount = parseEpic('1.5');
    final result = await payBySlate(
      sender: alice,
      recipient: bob,
      amount: amount,
    );
    expect(result.posted, isTrue);
    expect(result.slate.amount, amount);

    await EpicTestChain.mineBlocks(miner, 1);

    final bobBalance = await bob.getBalance(minimumConfirmations: 1);
    expect(bobBalance.amountCurrentlySpendable, amount);
    final received = (await bob.getTransactions()).bySlateId(
      result.slate.slateId,
    )!;
    expect(received.type, EpicTxType.txReceived);
    expect(received.confirmed, isTrue);
    expect(received.amountCredited, amount);

    final sent = (await alice.getTransactions()).bySlateId(
      result.slate.slateId,
    )!;
    expect(sent.type, EpicTxType.txSent);
    expect(sent.confirmed, isTrue);
    expect(sent.fee, result.slate.fee);
    final aliceBalance = await alice.getBalance(minimumConfirmations: 1);
    expect(aliceBalance.amountLocked, BigInt.zero);
  });
}
