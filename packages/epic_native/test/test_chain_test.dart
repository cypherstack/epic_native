import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

import 'support.dart';

void main() {
  test('mined coinbase becomes spendable and a scan finds it', () async {
    final root = await makeTempDir('epic_chain_');
    final chainDir = Directory(p.join(root.path, 'chain'))..createSync();

    Future<EpicWalletClient> wallet(String id, {String? mnemonic}) async {
      final dir = Directory(p.join(root.path, id))..createSync();
      final client = await EpicTestChain.createWallet(
        chainDir: chainDir.path,
        walletDir: dir.path,
        clientId: id,
        mnemonic: mnemonic,
        password: 'pw',
      );
      addTearDown(client.close);
      return client;
    }

    final alice = await wallet('alice');
    final bob = await wallet('bob');
    expect(alice.network, EpicNetwork.automatedTesting);
    expect(
      (await alice.getAddress()).epicboxAddress,
      isNot((await bob.getAddress()).epicboxAddress),
    );

    final height = await EpicTestChain.mineBlocks(alice, 10);
    expect(height, 10);

    final tip = await alice.getChainHeight();
    expect(tip.height, height);
    expect(tip.hash, hasLength(64));

    final balance = await alice.getBalance(minimumConfirmations: 1);
    expect(balance.refreshedFromNode, isTrue);
    expect(balance.lastConfirmedHeight, height);
    expect(balance.amountCurrentlySpendable, greaterThan(BigInt.zero));
    expect(balance.amountImmature, greaterThan(BigInt.zero));
    expect(balance.total, greaterThanOrEqualTo(balance.spendable));
    expect((await bob.getBalance(minimumConfirmations: 1)).total, BigInt.zero);

    final log = await alice.getTransactions();
    expect(log.refreshedFromNode, isTrue);
    expect(log.transactions, hasLength(10));
    expect(
      log.transactions.map((t) => t.type),
      everyElement(EpicTxType.confirmedCoinbase),
    );
    expect(log.transactions.map((t) => t.messages), everyElement(isNull));

    // A second wallet from the same phrase knows nothing until it scans.
    final restored = await wallet(
      'restored',
      mnemonic: await alice.getMnemonic('pw'),
    );
    expect(await restored.getAddress(), await alice.getAddress());
    expect(
      (await restored.getBalance(refreshFromNode: false)).total,
      BigInt.zero,
    );

    final events = <EpicWalletEvent>[];
    final subscription = restored.events.listen(events.add);
    addTearDown(subscription.cancel);

    var next = 1;
    final reached = <int>[];
    while (true) {
      final result = await restored.scan(startHeight: next, blockCount: 4);
      expect(result.tipHeight, height);
      reached.add(result.scannedHeight);
      // The height reached is saved as the wallet's last confirmed one.
      final saved = await restored.getBalance(refreshFromNode: false);
      expect(saved.lastConfirmedHeight, result.scannedHeight);
      if (result.scannedHeight >= result.tipHeight) break;
      next = result.scannedHeight;
    }
    expect(reached, [5, 9, 10]);

    final found = await restored.getBalance(
      refreshFromNode: false,
      minimumConfirmations: 1,
    );
    expect(found.total, balance.total);
    expect(found.amountCurrentlySpendable, balance.amountCurrentlySpendable);
    expect(found.amountImmature, balance.amountImmature);

    await Future<void>.delayed(Duration.zero);
    final started = events.whereType<EpicScanStarted>().toList();
    final finished = events.whereType<EpicScanFinished>().toList();
    expect(started.map((e) => e.startHeight), [1, 5, 9]);
    expect(started.map((e) => e.blockCount), everyElement(4));
    expect(finished.map((e) => e.result?.scannedHeight), reached);
    expect(finished.map((e) => e.error), everyElement(isNull));
    expect(events.first, isA<EpicScanStarted>());
    expect(events.last, isA<EpicScanFinished>());
  });

  test('reusing a client id re-attaches the same wallet', () async {
    final root = await makeTempDir('epic_chain_');
    final chainDir = Directory(p.join(root.path, 'chain'))..createSync();
    final walletDir = Directory(p.join(root.path, 'w'))..createSync();

    Future<EpicWalletClient> attach() => EpicTestChain.createWallet(
      chainDir: chainDir.path,
      walletDir: walletDir.path,
      clientId: 'carol',
      password: 'pw',
    );

    final first = await attach();
    final address = await first.getAddress();
    await first.close();
    final second = await attach();
    addTearDown(second.close);
    expect(await second.getAddress(), address);
  });

  test('mineBlocks on a closed wallet throws StateError', () async {
    final root = await makeTempDir('epic_chain_');
    final chainDir = Directory(p.join(root.path, 'chain'))..createSync();
    final walletDir = Directory(p.join(root.path, 'w'))..createSync();
    final wallet = await EpicTestChain.createWallet(
      chainDir: chainDir.path,
      walletDir: walletDir.path,
      clientId: 'dave',
      password: 'pw',
    );
    await wallet.close();
    expect(() => EpicTestChain.mineBlocks(wallet, 1), throwsStateError);
  });

  test('mineBlocks refuses a count below 1', () async {
    final root = await makeTempDir('epic_chain_');
    final chainDir = Directory(p.join(root.path, 'chain'))..createSync();
    final walletDir = Directory(p.join(root.path, 'w'))..createSync();
    final wallet = await EpicTestChain.createWallet(
      chainDir: chainDir.path,
      walletDir: walletDir.path,
      clientId: 'erin',
      password: 'pw',
    );
    addTearDown(wallet.close);
    expect(() => EpicTestChain.mineBlocks(wallet, 0), throwsArgumentError);
    expect(() => EpicTestChain.mineBlocks(wallet, -1), throwsArgumentError);
  });
}
