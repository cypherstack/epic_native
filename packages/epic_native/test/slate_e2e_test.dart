import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:test/test.dart';

import 'chain_support.dart';

void main() {
  test('a send carried as slates', () async {
    final w = await setUpWallets();
    final amount = epic;

    // Heights 1 and 2 are mature at height 5.
    final start = await balanceOf(w.alice);
    expect(start.spendable, reward * BigInt.two);
    expect(start.total, reward * BigInt.from(5));

    // The estimate spends one output. Its total is the value of the
    // outputs it would spend.
    final estimate = await w.alice.estimateFee(
      amount: amount,
      minimumConfirmations: 1,
    );
    expect(estimate, EpicFeeEstimate(fee: fee, amount: amount, total: reward));
    // Spending every output costs less: an input lowers the fee.
    final all = await w.alice.estimateFee(
      amount: amount,
      minimumConfirmations: 1,
      selectionStrategyIsAll: true,
    );
    expect(all.fee, BigInt.from(700000));
    expect(all.total, reward * BigInt.two);

    final s1 = await w.alice.initSend(sendOf(amount, message: 'for bob'));
    final id = s1.slateId;
    expect(s1.amount, amount);
    expect(s1.fee, fee);
    final change = s1.commitId!;
    expect(change, hasLength(66));
    // The slate is the JSON every EPIC wallet reads: version 3, with the
    // sender's input and change output in it.
    final j1 = jsonObject(s1.slateJson);
    expect(j1['id'], id);
    expect((j1['version_info']! as Map<String, Object?>)['version'], 3);
    expect(j1['num_participants'], 2);
    expect(j1['amount'], '$amount');
    expect(j1['fee'], '$fee');
    expect(bodyList(s1.slateJson, 'inputs'), hasLength(1));
    expect(outputCommits(s1.slateJson), [change]);

    // The send is logged and its input locked on Alice's side.
    final sent = await entryFor(w.alice, id);
    expect(sent.type, EpicTxType.txSentCreated);
    expect(sent.type.isSent, isTrue);
    expect(sent.address, isNull);
    expect(sent.confirmed, isFalse);
    expect(sent.confirmationTime, isNull);
    expect(sent.confirmationHeight, isNull);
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
    expect(sent.paymentProofJson, isNull);
    expect(
      DateTime.now().toUtc().difference(sent.creationTime).inMinutes.abs(),
      lessThan(5),
    );
    final locked = await balanceOf(w.alice, refresh: false);
    expect(locked.amountLocked, reward);
    expect(locked.spendable, reward);
    expect(locked.amountAwaitingFinalization, reward - amount - fee);

    // Bob takes the slate as it is and needs no node for it.
    final s2 = await w.bob.receive(s1.slateJson);
    expect(s2.slateId, id);
    expect(s2.amount, amount);
    expect(s2.fee, fee);
    // Outputs are kept in the order of their commitments, so the first one
    // is either side's.
    final both = outputCommits(s2.slateJson);
    expect(both, hasLength(2));
    expect(both, contains(change));
    expect(s2.commitId, both.first);
    final received = both.singleWhere((commit) => commit != change);
    final incoming = await entryFor(w.bob, id);
    expect(incoming.type, EpicTxType.txReceived);
    expect(incoming.type.isReceived, isTrue);
    expect(incoming.confirmed, isFalse);
    expect(incoming.amountCredited, amount);
    expect(incoming.amountDebited, BigInt.zero);
    expect(incoming.fee, isNull);
    expect(incoming.numOutputs, 1);
    expect(incoming.messages!.first.message, 'for bob');
    // The wallet counts an output of a transaction that is not on the
    // chain yet as awaiting finalization, on the recipient's side too.
    final waiting = await balanceOf(w.bob, refresh: false);
    expect(waiting.amountAwaitingFinalization, amount);
    expect(waiting.total, BigInt.zero);
    // Receiving twice is refused.
    await expectLater(
      w.bob.receive(s1.slateJson),
      throwsA(isA<EpicTransactionException>()),
    );

    final s3 = await w.alice.finalize(s2.slateJson);
    expect(s3.posted, isTrue);
    expect(s3.postError, isNull);
    expect(s3.slate.slateId, id);
    expect(s3.slate.amount, amount);
    expect(s3.slate.fee, fee);
    expect(
      outputCommits(s3.slate.slateJson),
      unorderedEquals(<String>[change, received]),
    );
    // The transaction context is gone once finalized.
    await expectLater(
      w.alice.finalize(s2.slateJson),
      throwsA(isA<EpicNotFoundException>()),
    );

    // The broadcast mined height 6; one more block and both sides see the
    // transaction confirmed.
    expect(await EpicTestChain.mineBlocks(w.alice, 1), 7);
    final confirmed = await entryFor(w.alice, id, refresh: true);
    expect(confirmed.type, EpicTxType.txSent);
    expect(confirmed.confirmed, isTrue);
    expect(confirmed.confirmationHeight, isNotNull);
    expect(confirmed.confirmationTime, isNotNull);
    final arrived = await entryFor(w.bob, id, refresh: true);
    expect(arrived.type, EpicTxType.txReceived);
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

  test('an empty message stays a message', () async {
    final w = await setUpWallets();
    await balanceOf(w.alice);
    final empty = await w.alice.initSend(sendOf(epic, message: ''));
    expect(
      (await entryFor(w.alice, empty.slateId)).messages!.first.message,
      '',
    );
    await w.alice.cancelTransaction(slateId: empty.slateId);
    final none = await w.alice.initSend(sendOf(epic));
    expect(
      (await entryFor(w.alice, none.slateId)).messages!.first.message,
      isNull,
    );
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
    expect(cancelled.type.isSent, isFalse);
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
    await w.bob.receive(s1.slateJson);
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

  test('a pasted foreign API URL reaches the same HTTP endpoint', () async {
    final w = await setUpWallets();
    await balanceOf(w.alice);
    final peer = await WalletPeer.start(w.bob, PeerAnswer.receives);
    final sent = await w.alice.send(
      sendOf(epic),
      address: '${peer.url}/v2/foreign/',
    );
    expect(sent.amount, epic);
    expect(peer.asked, ['check_version', 'receive_tx']);
  });

  test('a send to an http address completes in one call', () async {
    final w = await setUpWallets();
    await balanceOf(w.alice);
    final peer = await WalletPeer.start(w.bob, PeerAnswer.receives);

    // With a trailing slash, as a person may paste it.
    final sent = await w.alice.send(
      sendOf(epic, message: 'hi'),
      address: '${peer.url}/',
    );
    final id = sent.slateId;
    expect(sent.amount, epic);
    expect(sent.fee, fee);
    expect(peer.asked, ['check_version', 'receive_tx']);
    expect(jsonObject(sent.slateJson)['id'], id);
    expect(outputCommits(sent.slateJson), hasLength(2));

    // The send posted the transaction, which mined height 6.
    expect(await EpicTestChain.mineBlocks(w.alice, 1), 7);
    final a = await entryFor(w.alice, id, refresh: true);
    expect(a.type, EpicTxType.txSent);
    expect(a.confirmed, isTrue);
    expect(a.fee, fee);
    final r = await entryFor(w.bob, id, refresh: true);
    expect(r.type, EpicTxType.txReceived);
    expect(r.confirmed, isTrue);
    expect(r.messages!.first.message, 'hi');
    expect((await balanceOf(w.bob, refresh: false)).spendable, epic);
    expect(
      (await balanceOf(w.alice, refresh: false)).amountLocked,
      BigInt.zero,
    );
  });

  test('a failed send to an http address locks nothing', () async {
    final w = await setUpWallets();
    final before = await balanceOf(w.alice);
    final logged = (await w.alice.getTransactions(refreshFromNode: false))
        .transactions
        .length;

    // A peer whose answer cannot be read, and one that refuses the slate.
    // One that takes no connection at all is retried for a while first.
    for (final (answer, methods, text) in [
      (PeerAnswer.broken, <String>[], 'could not be read'),
      (
        PeerAnswer.refuses,
        ['check_version', 'receive_tx'],
        'did not return a slate',
      ),
    ]) {
      final peer = await WalletPeer.start(w.bob, answer);
      await expectLater(
        w.alice.send(sendOf(epic), address: peer.url),
        throwsA(
          isA<EpicHttpException>().having(
            (e) => e.message,
            'message',
            contains(text),
          ),
        ),
        reason: answer.name,
      );
      expect(peer.asked, methods, reason: answer.name);
      final after = await balanceOf(w.alice, refresh: false);
      expect(after.amountLocked, BigInt.zero, reason: answer.name);
      expect(after.spendable, before.spendable, reason: answer.name);
      expect(
        (await w.alice.getTransactions(refreshFromNode: false)).transactions,
        hasLength(logged),
        reason: answer.name,
      );
    }
    expect(
      (await w.bob.getTransactions(refreshFromNode: false)).transactions,
      isEmpty,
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
    final quote = await w.alice.estimateFee(
      amount: BigInt.zero,
      minimumConfirmations: 1,
      selectionStrategyIsAll: true,
    );
    expect(quote.amount, BigInt.zero);
    expect(quote.fee, BigInt.from(700000));
    expect(quote.total, spendable);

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

    // Slates that are not.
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
