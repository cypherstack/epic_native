import 'dart:convert';
import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

import 'support.dart';

/// Block reward on the test chain.
final BigInt reward = BigInt.from(2380952380);
final BigInt epic = BigInt.from(1000000000);

/// A valid ed25519 public key that no wallet here holds: the curve's base
/// point. A wallet that encrypts a Slatepack to it can still read it back,
/// and so learn its own Slatepack key from the `sender`.
const String strangerKey =
    '5866666666666666666666666666666666666666666666666666666666666666';

/// Alice and Bob on a fresh chain in a temporary directory, with [blocks]
/// mined to Alice. Coinbase maturity on this chain is 3, so with 5 blocks
/// the rewards of heights 1 and 2 are spendable at one confirmation.
class Wallets {
  Wallets(this.alice, this.bob, this._root, this._chainDir);

  final EpicWalletClient alice;
  final EpicWalletClient bob;
  final Directory _root;
  final Directory _chainDir;

  /// One more wallet on the same chain.
  Future<EpicWalletClient> another(String id) => _wallet(_root, _chainDir, id);
}

Future<EpicWalletClient> _wallet(
  Directory root,
  Directory chainDir,
  String id,
) async {
  final dir = Directory(p.join(root.path, id))..createSync();
  final client = await EpicTestChain.createWallet(
    chainDir: chainDir.path,
    walletDir: dir.path,
    clientId: id,
    password: 'pw',
  );
  addTearDown(client.close);
  return client;
}

Future<Wallets> setUpWallets({int blocks = 5}) async {
  final root = await makeTempDir('epic_slatepack_');
  final chainDir = Directory(p.join(root.path, 'chain'))..createSync();
  final alice = await _wallet(root, chainDir, 'alice');
  final bob = await _wallet(root, chainDir, 'bob');
  if (blocks > 0) await EpicTestChain.mineBlocks(alice, blocks);
  return Wallets(alice, bob, root, chainDir);
}

Future<EpicBalance> balanceOf(EpicWalletClient wallet, {bool refresh = true}) =>
    wallet.getBalance(refreshFromNode: refresh, minimumConfirmations: 1);

Future<EpicTxLogEntry> entryFor(
  EpicWalletClient wallet,
  String slateId, {
  bool refresh = false,
}) async {
  final list = await wallet.getTransactions(refreshFromNode: refresh);
  final matches = list.transactions.where((e) => e.slateId == slateId);
  expect(matches, hasLength(1), reason: 'entries for $slateId');
  return matches.single;
}

EpicSendArgs sendOf(BigInt amount, {String? message}) =>
    EpicSendArgs(amount: amount, minimumConfirmations: 1, message: message);

/// The key [wallet] signs its encrypted Slatepacks with.
Future<String> slatepackKeyOf(EpicWalletClient wallet, String slateJson) async {
  final sealed = await wallet.encodeSlatepack(
    slateJson,
    recipient: strangerKey,
  );
  expect(sealed.isEncrypted, isTrue);
  final opened = await wallet.decodeSlatepack(sealed.armored);
  expect(opened.recipient, strangerKey);
  return opened.sender!;
}

Map<String, Object?> _object(String json) =>
    jsonDecode(json) as Map<String, Object?>;

List<Object?> _bodyList(String slateJson, String key) {
  final tx = _object(slateJson)['tx']! as Map<String, Object?>;
  final body = tx['body']! as Map<String, Object?>;
  return body[key]! as List<Object?>;
}

void main() {
  test('a send carried as plain Slatepacks', () async {
    final w = await setUpWallets();
    final amount = epic;

    // Heights 1 and 2 are mature at height 5.
    final start = await balanceOf(w.alice);
    expect(start.spendable, reward * BigInt.two);

    // The estimate spends one output. Its total is the value of the
    // outputs it would spend.
    final estimate = await w.alice.estimateFee(
      amount: amount,
      minimumConfirmations: 1,
    );
    expect(
      estimate,
      EpicFeeEstimate(fee: BigInt.from(8000000), amount: amount, total: reward),
    );
    final fee = estimate.fee;
    // Spending every output costs less: an input lowers the fee.
    final all = await w.alice.estimateFee(
      amount: amount,
      minimumConfirmations: 1,
      selectionStrategyIsAll: true,
    );
    expect(all.fee, BigInt.from(7000000));
    expect(all.total, reward * BigInt.two);

    final s1 = await w.alice.initSend(sendOf(amount, message: 'for bob'));
    final id = s1.slateId;
    expect(s1.amount, amount);
    expect(s1.fee, fee);
    final change = s1.commitId!;
    expect(change, hasLength(66));
    expect(_object(s1.slateJson)['id'], id);
    expect(_bodyList(s1.slateJson, 'outputs'), hasLength(1));

    // The send is logged and its input locked on Alice's side.
    final sent = await entryFor(w.alice, id);
    expect(sent.type, EpicTxType.txSent);
    expect(sent.address, 'offline');
    expect(sent.confirmed, isFalse);
    expect(sent.confirmationTime, isNull);
    expect(sent.amountDebited, reward);
    expect(sent.amountCredited, reward - amount - fee);
    expect(sent.netAmount, -(amount + fee));
    expect(sent.fee, fee);
    expect(sent.numInputs, 1);
    expect(sent.numOutputs, 1);
    expect(sent.messages!.first.id, '0');
    expect(sent.messages!.first.message, 'for bob');
    expect(sent.storedTx, '$id.epictx');
    expect(sent.kernelExcess, hasLength(66));
    expect(
      DateTime.now().toUtc().difference(sent.creationTime).inMinutes.abs(),
      lessThan(5),
    );
    final locked = await balanceOf(w.alice, refresh: false);
    expect(locked.amountLocked, reward);
    expect(locked.spendable, reward);
    expect(locked.amountAwaitingFinalization, reward - amount - fee);

    // Anyone can read a plain Slatepack, with or without a wallet.
    final p1 = await w.alice.encodeSlatepack(s1.slateJson);
    expect(p1.isEncrypted, isFalse);
    expect(p1.armored, startsWith('BEGINSLATE_BIN. '));
    expect(p1.armored, endsWith('. ENDSLATE_BIN.'));
    final d1 = await w.bob.decodeSlatepack(p1.armored);
    expect(
      await EpicWalletClient.decodeSlatepackWithoutWallet(
        p1.armored,
        EpicNetwork.automatedTesting,
      ),
      d1,
    );
    expect(d1.slateId, id);
    expect(d1.content, EpicSlatepackContent.sendInitial);
    expect(d1.amount, amount);
    expect(d1.fee, fee);
    expect(d1.isEncrypted, isFalse);
    expect(d1.sender, isNull);
    expect(d1.recipient, isNull);
    // A Slatepack carries no inputs or outputs: each side adds its own.
    expect(_bodyList(d1.slateJson, 'inputs'), isEmpty);
    expect(_bodyList(d1.slateJson, 'outputs'), isEmpty);

    final s2 = await w.bob.receive(d1.slateJson);
    expect(s2.slateId, id);
    expect(s2.amount, amount);
    expect(s2.fee, fee);
    final received = s2.commitId!;
    expect(received, hasLength(66));
    expect(received, isNot(change));
    final incoming = await entryFor(w.bob, id);
    expect(incoming.type, EpicTxType.txReceived);
    expect(incoming.confirmed, isFalse);
    expect(incoming.amountCredited, amount);
    expect(incoming.amountDebited, BigInt.zero);
    expect(incoming.fee, isNull);
    expect(incoming.numOutputs, 1);
    // The wallet counts an output of a transaction that is not on the
    // chain yet as awaiting finalization, on the recipient's side too.
    final waiting = await balanceOf(w.bob, refresh: false);
    expect(waiting.amountAwaitingFinalization, amount);
    expect(waiting.total, BigInt.zero);
    // Receiving twice is refused.
    await expectLater(
      w.bob.receive(d1.slateJson),
      throwsA(isA<EpicTransactionException>()),
    );

    // The answer names the slate. Its amount and fee read as 0: a response
    // Slatepack does not carry them.
    final p2 = await w.bob.encodeSlatepack(s2.slateJson);
    final d2 = await w.alice.decodeSlatepack(p2.armored);
    expect(d2.slateId, id);
    expect(d2.content, EpicSlatepackContent.sendResponse);
    expect(d2.amount, BigInt.zero);
    expect(d2.fee, BigInt.zero);

    final s3 = await w.alice.finalize(d2.slateJson);
    expect(s3.posted, isTrue);
    expect(s3.slate.slateId, id);
    expect(s3.slate.amount, amount);
    expect(s3.slate.fee, fee);
    final outputs = _bodyList(
      s3.slate.slateJson,
      'outputs',
    ).map((o) => (o! as Map<String, Object?>)['commit']).toList();
    expect(outputs, unorderedEquals(<String>[change, received]));
    final full = await EpicWalletClient.encodeSlatepackWithoutWallet(
      s3.slate.slateJson,
      EpicNetwork.automatedTesting,
    );
    expect(
      (await w.bob.decodeSlatepack(full.armored)).content,
      EpicSlatepackContent.fullSlate,
    );
    // The transaction context is gone once finalized.
    await expectLater(
      w.alice.finalize(d2.slateJson),
      throwsA(isA<EpicNotFoundException>()),
    );

    // The broadcast mined height 6; one more block and both sides see the
    // transaction confirmed.
    expect(await EpicTestChain.mineBlocks(w.alice, 1), 7);
    final confirmed = await entryFor(w.alice, id, refresh: true);
    expect(confirmed.type, EpicTxType.txSent);
    expect(confirmed.confirmed, isTrue);
    expect(confirmed.outputHeight, 6);
    expect(confirmed.confirmationTime, isNotNull);
    final arrived = await entryFor(w.bob, id, refresh: true);
    expect(arrived.confirmed, isTrue);
    expect(arrived.kernelExcess, confirmed.kernelExcess);
    final bobBalance = await balanceOf(w.bob, refresh: false);
    expect(bobBalance.spendable, amount);
    expect(bobBalance.total, amount);
    expect(
      (await balanceOf(w.alice, refresh: false)).amountLocked,
      BigInt.zero,
    );
  });

  test('a send carried as encrypted Slatepacks', () async {
    final w = await setUpWallets();
    final carol = await w.another('carol');
    final s1 = await w.alice.initSend(sendOf(epic));
    final id = s1.slateId;
    final aliceKey = await slatepackKeyOf(w.alice, s1.slateJson);
    final bobKey = await slatepackKeyOf(w.bob, s1.slateJson);
    expect(aliceKey, hasLength(64));
    expect(aliceKey, isNot(bobKey));
    // The same key every time.
    expect(await slatepackKeyOf(w.alice, s1.slateJson), aliceKey);

    // What follows an @ in the recipient is ignored.
    final sealed = await w.alice.encodeSlatepack(
      s1.slateJson,
      recipient: '$bobKey@epicbox.epic.mw',
    );
    expect(sealed.isEncrypted, isTrue);
    expect(sealed.armored, startsWith('BEGINSLATEPACK. '));
    expect(sealed.armored, endsWith('. ENDSLATEPACK.'));

    // Reading it takes a wallet, and one of the two it was made between.
    await expectLater(
      EpicWalletClient.decodeSlatepackWithoutWallet(
        sealed.armored,
        EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicSlateException>()),
    );
    await expectLater(
      carol.decodeSlatepack(sealed.armored),
      throwsA(isA<EpicSlateException>()),
    );
    final d1 = await w.bob.decodeSlatepack(sealed.armored);
    expect(await w.alice.decodeSlatepack(sealed.armored), d1);
    expect(d1.slateId, id);
    expect(d1.content, EpicSlatepackContent.sendInitial);
    expect(d1.isEncrypted, isTrue);
    expect(d1.sender, aliceKey);
    expect(d1.recipient, bobKey);
    expect(d1.amount, epic);

    final s2 = await w.bob.receive(d1.slateJson);
    final back = await w.bob.encodeSlatepack(
      s2.slateJson,
      recipient: d1.sender,
    );
    expect(back.isEncrypted, isTrue);
    await expectLater(
      carol.decodeSlatepack(back.armored),
      throwsA(isA<EpicSlateException>()),
    );
    final d2 = await w.alice.decodeSlatepack(back.armored);
    expect(d2.content, EpicSlatepackContent.sendResponse);
    expect(d2.sender, bobKey);
    expect(d2.recipient, aliceKey);
    expect((await w.alice.finalize(d2.slateJson)).posted, isTrue);
    await EpicTestChain.mineBlocks(w.alice, 1);
    expect((await entryFor(w.bob, id, refresh: true)).confirmed, isTrue);
    expect((await balanceOf(w.bob, refresh: false)).spendable, epic);

    // Encrypting takes a whole key.
    for (final bad in ['nope', bobKey.substring(2), '@epicbox.epic.mw']) {
      await expectLater(
        w.alice.encodeSlatepack(s1.slateJson, recipient: bad),
        throwsA(isA<EpicInvalidAddressException>()),
        reason: bad,
      );
    }
  });

  test('cancel by slate id and by transaction id', () async {
    final w = await setUpWallets();
    final spendable = (await balanceOf(w.alice)).spendable;

    // By slate id.
    var s1 = await w.alice.initSend(sendOf(epic));
    expect((await balanceOf(w.alice, refresh: false)).amountLocked, reward);
    await w.alice.cancelTransaction(slateId: s1.slateId);
    final cancelled = await entryFor(w.alice, s1.slateId);
    expect(cancelled.type, EpicTxType.txSentCancelled);
    expect(cancelled.type.isCancelled, isTrue);
    final freed = await balanceOf(w.alice, refresh: false);
    expect(freed.amountLocked, BigInt.zero);
    expect(freed.spendable, spendable);
    // A cancelled transaction cannot be cancelled again, and a coinbase
    // not at all.
    await expectLater(
      w.alice.cancelTransaction(slateId: s1.slateId),
      throwsA(isA<EpicTransactionException>()),
    );
    await expectLater(
      w.alice.cancelTransaction(txId: 0),
      throwsA(isA<EpicTransactionException>()),
    );

    // By transaction id, and the recipient's side by slate id.
    s1 = await w.alice.initSend(sendOf(epic));
    final p1 = await w.alice.encodeSlatepack(s1.slateJson);
    final d1 = await w.bob.decodeSlatepack(p1.armored);
    await w.bob.receive(d1.slateJson);
    expect(
      (await balanceOf(w.bob, refresh: false)).amountAwaitingFinalization,
      epic,
    );
    final txId = (await entryFor(w.alice, s1.slateId)).id;
    await w.alice.cancelTransaction(txId: txId);
    expect(
      (await entryFor(w.alice, s1.slateId)).type,
      EpicTxType.txSentCancelled,
    );
    expect(
      (await balanceOf(w.alice, refresh: false)).amountLocked,
      BigInt.zero,
    );
    await w.bob.cancelTransaction(slateId: s1.slateId);
    expect(
      (await entryFor(w.bob, s1.slateId)).type,
      EpicTxType.txReceivedCancelled,
    );
    expect(
      (await balanceOf(w.bob, refresh: false)).amountAwaitingFinalization,
      BigInt.zero,
    );

    // Unknown transactions, and no transaction named at all.
    await expectLater(
      w.alice.cancelTransaction(
        slateId: '1194c530-cf6f-42db-a0f3-9e5fa0118756',
      ),
      throwsA(isA<EpicNotFoundException>()),
    );
    await expectLater(
      w.alice.cancelTransaction(txId: 99),
      throwsA(isA<EpicNotFoundException>()),
    );
    await expectLater(
      w.alice.cancelTransaction(),
      throwsA(isA<EpicInvalidArgumentException>()),
    );
    await expectLater(
      w.alice.cancelTransaction(slateId: 'not-a-uuid'),
      throwsA(isA<EpicInvalidArgumentException>()),
    );
  });

  test('a send to a wallet that does not answer locks nothing', () async {
    final w = await setUpWallets();
    final before = await balanceOf(w.alice);
    final logged = (await w.alice.getTransactions(refreshFromNode: false))
        .transactions
        .length;

    // A peer that answers every request with an error. One that takes no
    // connection at all is retried for half a minute first.
    final peer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => peer.close(force: true));
    var asked = 0;
    peer.listen((request) async {
      asked++;
      await request.drain<void>();
      request.response.statusCode = HttpStatus.internalServerError;
      await request.response.close();
    });

    await expectLater(
      w.alice.send(sendOf(epic), address: 'http://127.0.0.1:${peer.port}'),
      throwsA(isA<EpicHttpException>()),
    );
    expect(asked, greaterThan(0));
    final after = await balanceOf(w.alice, refresh: false);
    expect(after.amountLocked, BigInt.zero);
    expect(after.spendable, before.spendable);
    expect(
      (await w.alice.getTransactions(refreshFromNode: false)).transactions,
      hasLength(logged),
    );
  });

  test('errors', () async {
    final w = await setUpWallets();
    final spendable = (await balanceOf(w.alice)).spendable;

    // Send arguments the library refuses.
    for (final bad in [
      EpicSendArgs(amount: BigInt.zero, minimumConfirmations: 1),
      EpicSendArgs(amount: epic, minimumConfirmations: 0),
    ]) {
      await expectLater(
        w.alice.initSend(bad),
        throwsA(isA<EpicInvalidArgumentException>()),
        reason: '$bad',
      );
      await expectLater(
        w.alice.send(bad, address: 'http://127.0.0.1:1'),
        throwsA(isA<EpicInvalidArgumentException>()),
        reason: '$bad',
      );
    }
    await expectLater(
      w.alice.estimateFee(amount: BigInt.zero, minimumConfirmations: 1),
      throwsA(isA<EpicInvalidArgumentException>()),
    );

    // Where a send goes.
    for (final missing in ['', '  ']) {
      await expectLater(
        w.alice.send(sendOf(epic), address: missing),
        throwsA(isA<EpicInvalidArgumentException>()),
      );
    }
    for (final bad in ['nope', 'ftp://wallet.example', 'epicbox://nope']) {
      await expectLater(
        w.alice.send(sendOf(epic), address: bad),
        throwsA(isA<EpicInvalidAddressException>()),
        reason: bad,
      );
    }

    // Funds. The details carry the wallet's numbers.
    final tooMuch = BigInt.from(100) * epic;
    await expectLater(
      w.alice.estimateFee(amount: tooMuch, minimumConfirmations: 1),
      throwsA(
        isA<EpicInsufficientFundsException>()
            .having((e) => e.available, 'available', spendable)
            .having((e) => e.required, 'required', greaterThan(tooMuch)),
      ),
    );
    await expectLater(
      w.alice.initSend(sendOf(tooMuch)),
      throwsA(
        isA<EpicInsufficientFundsException>().having(
          (e) => e.available,
          'available',
          spendable,
        ),
      ),
    );
    // By default an output needs 10 confirmations, and the chain is 5 high.
    await expectLater(
      w.alice.initSend(EpicSendArgs(amount: epic)),
      throwsA(
        isA<EpicInsufficientFundsException>().having(
          (e) => e.available,
          'available',
          BigInt.zero,
        ),
      ),
    );
    await expectLater(
      w.alice.estimateFee(amount: epic),
      throwsA(isA<EpicInsufficientFundsException>()),
    );

    // Slates and Slatepacks that are not.
    for (final bad in ['{}', 'nope', '']) {
      await expectLater(
        w.bob.receive(bad),
        throwsA(isA<EpicSlateException>()),
        reason: bad,
      );
      await expectLater(
        w.alice.finalize(bad),
        throwsA(isA<EpicSlateException>()),
        reason: bad,
      );
      await expectLater(
        w.alice.encodeSlatepack(bad),
        throwsA(isA<EpicSlateException>()),
        reason: bad,
      );
      await expectLater(
        EpicWalletClient.encodeSlatepackWithoutWallet(
          bad,
          EpicNetwork.automatedTesting,
        ),
        throwsA(isA<EpicSlateException>()),
        reason: bad,
      );
    }
    for (final bad in [
      'hello',
      '',
      'BEGINSLATE_BIN. ENDSLATE_BIN.',
      // The wallet library panics on this one, a frame with too little in
      // it; the native library reports it as a damaged Slatepack.
      'BEGINSLATE_BIN. nope. ENDSLATE_BIN.',
      'BEGINSLATEPACK. nope. ENDSLATEPACK.',
    ]) {
      await expectLater(
        w.bob.decodeSlatepack(bad),
        throwsA(isA<EpicSlateException>()),
        reason: bad,
      );
      await expectLater(
        EpicWalletClient.decodeSlatepackWithoutWallet(
          bad,
          EpicNetwork.automatedTesting,
        ),
        throwsA(isA<EpicSlateException>()),
        reason: bad,
      );
    }

    // None of it recorded or locked anything.
    final log = await w.alice.getTransactions(refreshFromNode: false);
    expect(log.transactions, hasLength(5));
    expect(
      log.transactions.map((t) => t.type),
      everyElement(EpicTxType.confirmedCoinbase),
    );
    expect(
      (await w.bob.getTransactions(refreshFromNode: false)).transactions,
      isEmpty,
    );
    final after = await balanceOf(w.alice, refresh: false);
    expect(after.amountLocked, BigInt.zero);
    expect(after.spendable, spendable);
  });
}
