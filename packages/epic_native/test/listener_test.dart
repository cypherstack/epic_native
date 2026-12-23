// There is one Epicbox listener per process, and dart test runs the test
// files of a package in one process. Every test that starts a listener, or
// that depends on none running, is in this file, where they take turns.
library;

import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

import 'support.dart';

final BigInt epic = BigInt.from(1000000000);

Future<EpicWalletClient> _wallet(Directory root, String id) async {
  final dir = Directory(p.join(root.path, id))..createSync();
  final client = await EpicTestChain.createWallet(
    chainDir: p.join(root.path, 'chain'),
    walletDir: dir.path,
    clientId: id,
    password: 'pw',
  );
  addTearDown(client.close);
  return client;
}

Future<bool> _waitForStatus(
  int listenerId,
  EpicListenerStatus status, {
  Duration timeout = const Duration(seconds: 90),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (DateTime.now().isBefore(deadline)) {
    if (EpicWalletClient.listenerStatus(listenerId) == status) return true;
    await Future<void>.delayed(const Duration(milliseconds: 50));
  }
  return false;
}

void main() {
  test('a send to an Epicbox address needs a listener', () async {
    final root = await makeTempDir('epic_listener_');
    Directory(p.join(root.path, 'chain')).createSync();
    final alice = await _wallet(root, 'alice');
    final bob = await _wallet(root, 'bob');
    await EpicTestChain.mineBlocks(alice, 5);
    await alice.getBalance(minimumConfirmations: 1);
    expect(EpicWalletClient.currentListener(), isNull);

    await expectLater(
      alice.send(
        EpicSendArgs(amount: epic, minimumConfirmations: 1),
        address: (await bob.getAddress()).epicboxAddress,
      ),
      throwsA(
        isA<EpicHttpException>().having(
          (e) => e.message,
          'message',
          contains('EPICBOX is not started'),
        ),
      ),
    );
    final balance = await alice.getBalance(
      refreshFromNode: false,
      minimumConfirmations: 1,
    );
    expect(balance.amountLocked, BigInt.zero);
  });

  test('a relay that drops the connection fails the start', () async {
    // A port that takes connections and closes them at once.
    final relay = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    relay.listen((socket) => socket.destroy());
    addTearDown(relay.close);

    final root = await makeTempDir('epic_listener_');
    Directory(p.join(root.path, 'chain')).createSync();
    final alice = await _wallet(root, 'alice');

    await expectLater(
      alice.startListener(epicboxDomain: '127.0.0.1', epicboxPort: relay.port),
      throwsA(
        isA<EpicHttpException>()
            .having(
              (e) => e.message,
              'message',
              allOf(
                contains('ended while starting'),
                contains('127.0.0.1:${relay.port}'),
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
    // The failed listener was stopped, so the slot is free.
    expect(EpicWalletClient.currentListener(), isNull);
    // The wallet is as usable as before.
    expect((await alice.getAddress()).publicKey, hasLength(52));
  });

  test('a running listener holds the slot and its wallet', () async {
    // A relay that takes the connection and says nothing.
    final relay = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final held = <Socket>[];
    var letGo = false;
    relay.listen((socket) {
      if (letGo) {
        socket.destroy();
      } else {
        held.add(socket);
      }
    });
    addTearDown(() async {
      for (final socket in held) {
        socket.destroy();
      }
      await relay.close();
    });

    final root = await makeTempDir('epic_listener_');
    Directory(p.join(root.path, 'chain')).createSync();
    final alice = await _wallet(root, 'alice');
    final bob = await _wallet(root, 'bob');

    final listener = await alice.startListener(
      epicboxDomain: '127.0.0.1',
      epicboxPort: relay.port,
      settleTime: const Duration(milliseconds: 500),
    );
    expect(listener.walletHandle, alice.nativeHandle);
    expect(EpicWalletClient.currentListener(), listener);
    expect(
      EpicWalletClient.listenerStatus(listener.id),
      EpicListenerStatus.running,
    );

    // The one slot is taken, whichever wallet asks.
    for (final wallet in [alice, bob]) {
      await expectLater(
        wallet.startListener(epicboxDomain: '127.0.0.1', epicboxPort: relay.port),
        throwsA(
          isA<EpicWalletBusyException>().having(
            (e) => e.listenerId,
            'listenerId',
            listener.id,
          ),
        ),
      );
    }
    expect(EpicWalletClient.currentListener(), listener);

    // Closing the wallet cancels the listener. It goes when its connection
    // to the relay ends, and holds the wallet's directory until then.
    final aliceDir = alice.walletDir;
    await alice.close();
    expect(
      EpicWalletClient.listenerStatus(listener.id),
      EpicListenerStatus.stopping,
    );
    await expectLater(
      bob.startListener(epicboxDomain: '127.0.0.1', epicboxPort: relay.port),
      throwsA(isA<EpicWalletBusyException>()),
    );
    await expectLater(
      EpicWalletClient.delete(walletDir: aliceDir),
      throwsA(isA<EpicWalletBusyException>()),
    );

    // The relay lets go: the listener ends, and stopping it reports that
    // it ended because it was cancelled.
    letGo = true;
    for (final socket in held) {
      socket.destroy();
    }
    held.clear();
    expect(await _waitForStatus(listener.id, EpicListenerStatus.exited), isTrue);
    final stop = await EpicWalletClient.stopListener(listener.id);
    expect(stop.stopped, isTrue);
    expect(stop.error, isNull);
    expect(EpicWalletClient.currentListener(), isNull);

    // With the listener gone the directory is free again.
    final again = await _wallet(root, 'alice');
    expect(again.isClosed, isFalse);
  });
}
