// Sends over Epicbox and the life of a wallet's Epicbox listener, against a
// stand-in server in this process.
library;

import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:test/test.dart';

import 'chain_support.dart';

Future<bool> _waitForStatus(int listenerId, EpicListenerStatus status) =>
    waitUntil(
      () => EpicWalletClient.listenerStatus(listenerId) == status,
      timeout: const Duration(seconds: 20),
    );

/// A port that takes connections and closes them at once.
Future<int> _closingPort() async {
  final server = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
  server.listen((socket) => socket.destroy());
  addTearDown(server.close);
  return server.port;
}

const _stopped = EpicListenerStop(stopped: true, error: null);

void main() {
  test(
    'the Ok for ClientDetails cannot complete a pending subscription',
    () async {
      final w = await setUpWallets(blocks: 0);
      final box = await EpicboxStandIn.start();
      box.holdSubscriptions = true;
      await expectLater(
        w.alice.startListener(
          epicboxServer: box.server,
          startTimeout: const Duration(seconds: 2),
        ),
        throwsA(isA<EpicHttpException>()),
      );
      expect(box.count('Subscribe '), 1);
      expect(w.alice.currentListener(), isNull);
    },
  );

  test('a refused subscription fails the start and allows a retry', () async {
    final w = await setUpWallets(blocks: 0);
    final box = await EpicboxStandIn.start();
    box.refuseSubscriptions = true;
    await expectLater(
      w.alice.startListener(epicboxServer: box.server),
      throwsA(isA<EpicHttpException>()),
    );
    expect(w.alice.currentListener(), isNull);
    box.refuseSubscriptions = false;
    final listener = await w.alice.startListener(epicboxServer: box.server);
    expect(await EpicWalletClient.stopListener(listener.id), _stopped);
  });

  test('a send over Epicbox between two listening wallets', () async {
    final w = await setUpWallets();
    await balanceOf(w.alice);
    final box = await EpicboxStandIn.start();
    final aliceKey = (await w.alice.getAddress()).publicKey;
    final bobKey = (await w.bob.getAddress()).publicKey;

    // Each wallet has a listener of its own, and the start returns once it
    // is subscribed.
    expect(w.alice.currentListener(), isNull);
    final aliceListener = await w.alice.startListener(
      epicboxServer: box.server,
    );
    expect(await waitUntil(() => box.count('ClientDetails ') == 1), isTrue);
    final bobListener = await w.bob.startListener(epicboxServer: box.server);
    expect(aliceListener.walletHandle, w.alice.nativeHandle);
    expect(aliceListener.address, box.addressOf(aliceKey));
    expect(bobListener.address, box.addressOf(bobKey));
    expect(aliceListener.id, isNot(bobListener.id));
    expect(w.alice.currentListener(), aliceListener);
    expect(w.bob.currentListener(), bobListener);
    expect(
      EpicWalletClient.listenerStatus(aliceListener.id),
      EpicListenerStatus.running,
    );
    // ClientDetails gets its own Ok, so it must follow subscription.
    expect(await waitUntil(() => box.count('ClientDetails ') == 2), isTrue);
    expect(box.requests, [
      'Subscribe $aliceKey',
      'ClientDetails 4.0.0 listener 3.0.0',
      'Subscribe $bobKey',
      'ClientDetails 4.0.0 listener 3.0.0',
    ]);

    final sent = await w.alice.send(
      sendOf(epic, message: 'over epicbox'),
      address: box.addressOf(bobKey),
      epicboxServer: box.server,
    );
    final id = sent.slateId;
    expect(sent.amount, epic);
    expect(sent.fee, fee);
    expect(sent.commitId, hasLength(66));
    // What comes back is the slate as it was posted, with the sender's
    // part only.
    expect(jsonObject(sent.slateJson)['id'], id);
    expect(jsonObject(sent.slateJson)['participant_data'], hasLength(1));

    // Bob's listener confirms the slate, then Alice's confirms his answer,
    // which it does after it has finalized and posted the transaction.
    expect(
      await waitUntil(() => box.count('Made') >= 2),
      isTrue,
      reason: '${box.requests}',
    );
    expect(box.requests.where((r) => r.startsWith('PostSlate')), [
      'PostSlate ${box.addressOf(aliceKey)} ${box.addressOf(bobKey)}',
      'PostSlate ${box.addressOf(bobKey)} ${box.addressOf(aliceKey)}',
    ]);
    expect(box.requests.where((r) => r.startsWith('Made')), [
      'Made $bobKey 1',
      'Made $aliceKey 2',
    ]);
    expect(box.pending, 0);

    // The listeners are done with the node. On the test chain a wallet asks
    // its node one thing at a time, so they stop before anything else does.
    for (final listener in [aliceListener, bobListener]) {
      expect(await EpicWalletClient.stopListener(listener.id), _stopped);
    }
    expect(w.alice.currentListener(), isNull);

    // Each side has the other's address, and Alice's entry says the
    // transaction was seen in the node's pool.
    final pooled = await entryFor(w.alice, id);
    expect(pooled.type, EpicTxType.txSentMempool);
    expect(pooled.type.isSent, isTrue);
    expect(pooled.address, box.addressOf(bobKey));
    expect(pooled.messages!.first.message, 'over epicbox');
    final incoming = await entryFor(w.bob, id);
    expect(incoming.type, EpicTxType.txReceived);
    expect(incoming.address, box.addressOf(aliceKey));

    // The post mined height 6.
    expect(await EpicTestChain.mineBlocks(w.alice, 1), 7);
    final a = await entryFor(w.alice, id, refresh: true);
    expect(a.type, EpicTxType.txSent);
    expect(a.confirmed, isTrue);
    final r = await entryFor(w.bob, id, refresh: true);
    expect(r.confirmed, isTrue);
    expect(r.kernelExcess, a.kernelExcess);
    expect((await balanceOf(w.bob, refresh: false)).spendable, epic);
    expect(
      (await balanceOf(w.alice, refresh: false)).amountLocked,
      BigInt.zero,
    );
  });

  test('a slate waits on the server for its listener', () async {
    final w = await setUpWallets();
    await balanceOf(w.alice);
    final box = await EpicboxStandIn.start();
    final bobKey = (await w.bob.getAddress()).publicKey;

    // A send needs no listener of its own.
    final sent = await w.alice.send(
      sendOf(epic),
      address: box.addressOf(bobKey),
      epicboxServer: box.server,
    );
    expect(box.pending, 1);
    // The inputs are locked for the address the slate went to.
    final created = await entryFor(w.alice, sent.slateId);
    expect(created.type, EpicTxType.txSentCreated);
    expect(created.address, box.addressOf(bobKey));
    expect((await balanceOf(w.alice, refresh: false)).amountLocked, reward);
    expect(
      (await w.bob.getTransactions(refreshFromNode: false)).transactions,
      isEmpty,
    );

    final listener = await w.bob.startListener(epicboxServer: box.server);
    expect(await waitUntil(() => box.count('Made') >= 1), isTrue);
    expect(await EpicWalletClient.stopListener(listener.id), _stopped);
    expect((await entryFor(w.bob, sent.slateId)).type, EpicTxType.txReceived);
    // Bob's answer now waits for Alice.
    expect(box.pending, 1);

    // Until it is finalized the send can be cancelled.
    await w.alice.cancelTransaction(slateId: sent.slateId);
    expect(
      (await balanceOf(w.alice, refresh: false)).amountLocked,
      BigInt.zero,
    );
  });

  test('a failed send over Epicbox locks nothing', () async {
    final w = await setUpWallets();
    final before = await balanceOf(w.alice);
    final logged = (await w.alice.getTransactions(refreshFromNode: false))
        .transactions
        .length;
    final bobKey = (await w.bob.getAddress()).publicKey;
    Future<void> unchanged(String what) async {
      expect(
        (await w.alice.getTransactions(refreshFromNode: false)).transactions,
        hasLength(logged),
        reason: what,
      );
      final after = await balanceOf(w.alice, refresh: false);
      expect(after.amountLocked, BigInt.zero, reason: what);
      expect(after.spendable, before.spendable, reason: what);
    }

    // A server that refuses the slate.
    final box = await EpicboxStandIn.start();
    box.refusePosts = true;
    await expectLater(
      w.alice.send(
        sendOf(epic),
        address: box.addressOf(bobKey),
        epicboxServer: box.server,
      ),
      throwsA(
        isA<EpicHttpException>().having(
          (e) => e.message,
          'message',
          allOf(contains('refused the slate'), contains('not today')),
        ),
      ),
    );
    await unchanged('refused');

    // A server that cannot be reached.
    final port = await _closingPort();
    final closed = EpicboxServer(
      domain: '127.0.0.1',
      port: port,
      secure: false,
    );
    await expectLater(
      w.alice.send(
        sendOf(epic),
        address: closed.addressOf(bobKey),
        epicboxServer: closed,
      ),
      throwsA(
        isA<EpicHttpException>().having(
          (e) => e.message,
          'message',
          contains('ws://127.0.0.1:$port'),
        ),
      ),
    );
    await unchanged('unreachable');

    // The server is a host name, without a scheme.
    await expectLater(
      w.alice.send(
        sendOf(epic),
        address: box.addressOf(bobKey),
        epicboxServer: EpicboxServer(
          domain: 'ws://127.0.0.1',
          port: box.port,
          secure: false,
        ),
      ),
      throwsA(isA<EpicInvalidArgumentException>()),
    );
    await unchanged('arguments');
  });

  test('a server that drops the connection fails the start', () async {
    final w = await setUpWallets(blocks: 0);
    final port = await _closingPort();
    final closed = EpicboxServer(
      domain: '127.0.0.1',
      port: port,
      secure: false,
    );

    await expectLater(
      w.alice.startListener(epicboxServer: closed),
      throwsA(
        isA<EpicHttpException>()
            .having(
              (e) => e.message,
              'message',
              allOf(
                contains('ended while starting'),
                contains('ws://127.0.0.1:$port'),
              ),
            )
            .having((e) => e.details?['stopped'], 'stopped', isTrue)
            .having(
              (e) => e.details?['listener_id'],
              'listener_id',
              isA<int>(),
            ),
      ),
    );
    // The failed listener was stopped, so the wallet has none.
    expect(w.alice.currentListener(), isNull);
    expect(w.bob.currentListener(), isNull);
    // The wallet is as usable as before.
    expect((await w.alice.getAddress()).publicKey, hasLength(52));

    // The server is a host name, without a scheme.
    await expectLater(
      w.alice.startListener(
        epicboxServer: EpicboxServer(domain: 'wss://box.example'),
      ),
      throwsA(isA<EpicInvalidArgumentException>()),
    );
  });

  test('a server that never answers fails the start in time', () async {
    // It takes the connection and never sends its challenge.
    final silent = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    final held = <WebSocket>[];
    silent.listen(
      (request) async => held.add(await WebSocketTransformer.upgrade(request)),
    );
    addTearDown(() => silent.close(force: true));
    final w = await setUpWallets(blocks: 0);

    await expectLater(
      w.alice.startListener(
        epicboxServer: EpicboxServer(
          domain: '127.0.0.1',
          port: silent.port,
          secure: false,
        ),
        startTimeout: const Duration(seconds: 2),
      ),
      throwsA(
        isA<EpicHttpException>()
            .having(
              (e) => e.message,
              'message',
              contains('did not start within 2000 ms'),
            )
            .having((e) => e.details?['stopped'], 'stopped', isTrue),
      ),
    );
    expect(held, hasLength(1));
    // The listener that did not start was stopped, so the wallet has none.
    expect(w.alice.currentListener(), isNull);
  });

  test('a listener is its wallet\'s only one and ends with it', () async {
    final w = await setUpWallets(blocks: 0);
    final box = await EpicboxStandIn.start();
    var listener = await w.alice.startListener(epicboxServer: box.server);

    // One listener per wallet: a second start names the first.
    await expectLater(
      w.alice.startListener(epicboxServer: box.server),
      throwsA(
        isA<EpicWalletBusyException>().having(
          (e) => e.listenerId,
          'listenerId',
          listener.id,
        ),
      ),
    );
    // Another wallet's listener is its own affair.
    final bobs = await w.bob.startListener(epicboxServer: box.server);
    expect(await EpicWalletClient.stopListener(bobs.id), _stopped);
    expect(w.bob.currentListener(), isNull);
    expect(
      EpicWalletClient.listenerStatus(listener.id),
      EpicListenerStatus.running,
    );

    // Stopped and started again.
    expect(await EpicWalletClient.stopListener(listener.id), _stopped);
    expect(
      EpicWalletClient.listenerStatus(listener.id),
      EpicListenerStatus.exited,
    );
    listener = await w.alice.startListener(epicboxServer: box.server);
    expect(w.alice.currentListener(), listener);

    // An open wallet cannot be deleted from under its listener.
    final aliceDir = w.alice.walletDir;
    await expectLater(
      EpicWalletClient.delete(walletDir: aliceDir),
      throwsA(isA<EpicWalletBusyException>()),
    );

    // Closing the wallet stops the listener, which ends within its next
    // look at the connection.
    await w.alice.close();
    expect(
      await _waitForStatus(listener.id, EpicListenerStatus.exited),
      isTrue,
    );
    expect(await EpicWalletClient.stopListener(listener.id), _stopped);

    // With the listener gone the directory is free again.
    final again = await w.another('alice');
    expect(again.isClosed, isFalse);
    expect(again.currentListener(), isNull);
  });
}
