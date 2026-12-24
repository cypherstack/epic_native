import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/src/ffi/bindings.g.dart' as bindings;
import 'package:epic_native/src/ffi/memory.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

import 'support.dart';

void main() {
  test('create, getAddress, close, open gives the same address', () async {
    final dir = await makeTempDir();
    final first = await createTestWallet(dir);
    final address = await first.getAddress();
    expect(address.publicKey, hasLength(52));
    expect(address.index, 0);
    expect(first.walletDir, dir.path);
    expect(first.network, EpicNetwork.automatedTesting);
    await first.close();

    final second = await EpicWalletClient.open(
      config: testConfig(dir),
      password: 'pw',
    );
    addTearDown(second.close);
    expect(await second.getAddress(), address);
  });

  test('close during a call waits for it and frees the directory', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);

    var balanceSettled = false;
    final inFlight = wallet
        .getBalance(refreshFromNode: false)
        .whenComplete(() => balanceSettled = true);
    final closing = wallet.close();

    expect(wallet.isClosed, isTrue);
    expect(wallet.getBalance, throwsStateError);
    expect(identical(wallet.close(), closing), isTrue);

    final balance = await inFlight;
    await closing;
    expect(balanceSettled, isTrue);
    expect(balance.total, BigInt.zero);

    final reopened = await EpicWalletClient.open(
      config: testConfig(dir),
      password: 'pw',
    );
    addTearDown(reopened.close);
    expect(reopened.isClosed, isFalse);
  });

  test('close completes even if a queued call fails', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final failing = wallet.getMnemonic('wrong');
    final failed = expectLater(failing, throwsA(isA<EpicException>()));
    await wallet.close();
    await failed;
  });

  test('operations of one client run in call order', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final order = <int>[];
    final calls = [
      for (var i = 0; i < 4; i++)
        wallet.getBalance(refreshFromNode: false, minimumConfirmations: i).then(
          (b) {
            order.add(b.minimumConfirmations);
            return b;
          },
        ),
    ];
    await Future.wait(calls);
    expect(order, [0, 1, 2, 3]);
  });

  test('an error in one call does not stop the queue', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final bad = wallet.getMnemonic('wrong');
    final good = wallet.getAddress();
    await expectLater(bad, throwsA(isA<EpicInvalidPasswordException>()));
    expect((await good).publicKey, hasLength(52));
  });

  test('a second open of an open wallet throws WalletBusy', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    await expectLater(
      EpicWalletClient.open(config: testConfig(dir), password: 'pw'),
      throwsA(
        isA<EpicWalletBusyException>().having(
          (e) => e.walletDir,
          'walletDir',
          contains(p.basename(dir.path)),
        ),
      ),
    );
    await expectLater(
      EpicWalletClient.create(config: testConfig(dir), password: 'pw'),
      throwsA(isA<EpicWalletBusyException>()),
    );
    await expectLater(
      EpicWalletClient.delete(walletDir: dir.path),
      throwsA(isA<EpicWalletBusyException>()),
    );
    // The wallet is still usable and nothing was deleted.
    expect((await wallet.getAddress()).publicKey, hasLength(52));
    expect(Directory(p.join(dir.path, 'wallet_data')).existsSync(), isTrue);
  });

  test('a wrong password fails and leaves the directory free', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    await wallet.close();

    await expectLater(
      EpicWalletClient.open(config: testConfig(dir), password: 'nope'),
      throwsA(isA<EpicInvalidPasswordException>()),
    );
    final reopened = await EpicWalletClient.open(
      config: testConfig(dir),
      password: 'pw',
    );
    addTearDown(reopened.close);
  });

  test('open without a wallet throws WalletNotFound', () async {
    final dir = await makeTempDir();
    await expectLater(
      EpicWalletClient.open(config: testConfig(dir), password: 'pw'),
      throwsA(isA<EpicWalletNotFoundException>()),
    );
  });

  test('create over an existing wallet throws WalletExists', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    await wallet.close();
    await expectLater(
      EpicWalletClient.create(config: testConfig(dir), password: 'pw'),
      throwsA(isA<EpicWalletExistsException>()),
    );
  });

  test(
    'delete after close removes wallet_data and keeps the directory',
    () async {
      final dir = await makeTempDir();
      final wallet = await createTestWallet(dir);
      final walletData = Directory(p.join(dir.path, 'wallet_data'));
      expect(walletData.existsSync(), isTrue);
      await wallet.close();

      await EpicWalletClient.delete(walletDir: dir.path);
      expect(walletData.existsSync(), isFalse);
      expect(dir.existsSync(), isTrue);

      // Deleting again counts as success.
      await EpicWalletClient.delete(walletDir: dir.path);
    },
  );

  test('the mnemonic round trips and the password can change', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir, mnemonic: knownMnemonic);
    expect(await wallet.getMnemonic('pw'), knownMnemonic);
    await expectLater(
      wallet.getMnemonic('wrong'),
      throwsA(isA<EpicInvalidPasswordException>()),
    );
    await expectLater(
      wallet.changePassword('wrong', 'new'),
      throwsA(isA<EpicInvalidPasswordException>()),
    );
    await wallet.changePassword('pw', 'new');
    await wallet.close();

    await expectLater(
      EpicWalletClient.open(config: testConfig(dir), password: 'pw'),
      throwsA(isA<EpicInvalidPasswordException>()),
    );
    final reopened = await EpicWalletClient.open(
      config: testConfig(dir),
      password: 'new',
    );
    addTearDown(reopened.close);
    expect(await reopened.getMnemonic('new'), knownMnemonic);
  });

  test('a restored wallet has the address of the phrase', () async {
    final a = await makeTempDir();
    final first = await createTestWallet(a, mnemonic: knownMnemonic);
    final address = await first.getAddress();
    await first.close();

    final b = await makeTempDir();
    final second = await createTestWallet(b, mnemonic: knownMnemonic);
    expect(await second.getAddress(), address);
  });

  test('a node that cannot be reached is reported, not hidden', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    await expectLater(
      wallet.getChainHeight(),
      throwsA(isA<EpicNodeException>()),
    );
    final balance = await wallet.getBalance();
    expect(balance.refreshedFromNode, isFalse);
    await wallet.updateNetwork(
      nodeUrl: 'http://127.0.0.1:2',
      apiSecret: null,
      networkEnabled: true,
    );
    await expectLater(
      wallet.updateNetwork(
        nodeUrl: 'not a url',
        apiSecret: null,
        networkEnabled: true,
      ),
      throwsA(isA<EpicException>()),
    );
  });

  test('with the network off nothing connects', () async {
    final node = await _CountingServer.start();
    final peer = await _CountingServer.start();
    final dir = await makeTempDir();
    final config = EpicWalletConfig(
      walletDir: dir.path,
      network: EpicNetwork.automatedTesting,
      nodeUrl: node.url,
      networkEnabled: false,
    );
    final wallet = await EpicWalletClient.create(
      config: config,
      mnemonic: knownMnemonic,
      password: 'pw',
    );
    addTearDown(wallet.close);

    final offline = throwsA(
      isA<EpicNodeException>().having(
        (e) => e.details?['reason'],
        'reason',
        'network_disabled',
      ),
    );
    await expectLater(wallet.getChainHeight(), offline);
    await expectLater(wallet.getBalance(), offline);
    await expectLater(wallet.getTransactions(), offline);
    await expectLater(wallet.scan(startHeight: 1, blockCount: 10), offline);
    await expectLater(wallet.estimateFee(amount: BigInt.one), offline);
    await expectLater(
      wallet.initSend(EpicSendArgs(amount: BigInt.one)),
      offline,
    );
    await expectLater(
      wallet.send(EpicSendArgs(amount: BigInt.one), address: peer.url),
      offline,
    );
    await expectLater(wallet.finalize('{}'), offline);
    await expectLater(wallet.cancelTransaction(txId: 0), offline);
    await expectLater(wallet.startListener(), offline);

    // What needs no node still works.
    final balance = await wallet.getBalance(refreshFromNode: false);
    expect(balance.refreshedFromNode, isFalse);
    final log = await wallet.getTransactions(refreshFromNode: false);
    expect(log.transactions, isEmpty);
    expect((await wallet.getAddress()).publicKey, hasLength(52));
    // A receive asks the node nothing, so it gets as far as the slate.
    await expectLater(wallet.receive('{}'), throwsA(isA<EpicSlateException>()));
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(node.connections, 0);
    expect(peer.connections, 0);

    // The stateless check is not affected and shows that the server counts.
    await expectLater(
      EpicWalletClient.testNodeConnection(
        nodeUrl: node.url,
        network: EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicNodeException>()),
    );
    expect(await node.waitAbove(0), isTrue);

    final before = node.connections;
    await wallet.updateNetwork(
      nodeUrl: node.url,
      apiSecret: null,
      networkEnabled: true,
    );
    await expectLater(
      wallet.getChainHeight(),
      throwsA(
        isA<EpicNodeException>().having((e) => e.details, 'details', isNull),
      ),
    );
    expect(await node.waitAbove(before), isTrue);

    await wallet.updateNetwork(
      nodeUrl: node.url,
      apiSecret: null,
      networkEnabled: false,
    );
    final after = node.connections;
    await expectLater(wallet.getChainHeight(), offline);
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(node.connections, after);
    expect(peer.connections, 0);
  });

  test('testNodeConnection reads the version and the tip', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final asked = <String>[];
    server.listen((request) async {
      final body = jsonDecode(
        await utf8.decoder.bind(request).join(),
      ) as Map<String, Object?>;
      final method = body['method']! as String;
      asked.add(method);
      final Object result = switch (method) {
        'get_version' => {
          'Ok': {'node_version': '5.3.9', 'block_header_version': 2},
        },
        'get_tip' => {
          'Ok': {
            'height': 100,
            'last_block_pushed': 'ab' * 32,
            'prev_block_to_last': 'cd' * 32,
            'total_difficulty': 1,
          },
        },
        _ => throw StateError('unexpected $method'),
      };
      request.response
        ..headers.contentType = ContentType.json
        ..write(
          jsonEncode({'jsonrpc': '2.0', 'id': body['id'], 'result': result}),
        );
      await request.response.close();
    });

    final info = await EpicWalletClient.testNodeConnection(
      nodeUrl: 'http://127.0.0.1:${server.port}',
      network: EpicNetwork.mainnet,
    );
    expect(info.nodeVersion, '5.3.9');
    expect(info.blockHeaderVersion, 2);
    expect(info.height, 100);
    expect(info.hash, 'ab' * 32);
    expect(asked, ['get_version', 'get_tip']);

    asked.clear();
    final tip = await const EpicNativeBackend().getNodeTip(
      nodeUrl: 'http://127.0.0.1:${server.port}',
      network: EpicNetwork.mainnet,
    );
    expect(asked, ['get_tip']);
    expect(tip, EpicChainTip(height: 100, hash: 'ab' * 32));
  });

  test('testNodeConnection reports an unreachable node', () async {
    await expectLater(
      EpicWalletClient.testNodeConnection(
        nodeUrl: 'http://127.0.0.1:1',
        network: EpicNetwork.mainnet,
      ),
      throwsA(isA<EpicNodeException>()),
    );
    await expectLater(
      EpicWalletClient.testNodeConnection(
        nodeUrl: 'nope',
        network: EpicNetwork.mainnet,
      ),
      throwsA(isA<EpicInvalidArgumentException>()),
    );
  });

  test('a process holds wallets of one network at a time', () async {
    final dir = await makeTempDir();
    await createTestWallet(dir);
    for (final other in [EpicNetwork.mainnet, EpicNetwork.floonet]) {
      final otherDir = await makeTempDir();
      await expectLater(
        EpicWalletClient.create(
          config: testConfig(otherDir, network: other),
          mnemonic: knownMnemonic,
          password: 'pw',
        ),
        throwsA(isA<EpicNotSupportedException>()),
        reason: other.name,
      );
      // The refused create left nothing behind.
      expect(otherDir.listSync(), isEmpty, reason: other.name);
      await expectLater(
        EpicWalletClient.open(
          config: testConfig(dir, network: other),
          password: 'pw',
        ),
        throwsA(isA<EpicNotSupportedException>()),
        reason: other.name,
      );
    }
  });

  test('the events stream ends with EpicWalletClosed', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final events = <EpicWalletEvent>[];
    final done = Completer<void>();
    wallet.events.listen(events.add, onDone: done.complete);
    await wallet.close();
    await done.future;
    expect(events.last, isA<EpicWalletClosed>());
  });

  test('a failed scan is announced and the next one runs', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final events = <EpicWalletEvent>[];
    wallet.events.listen(events.add);

    // No node is reachable here, so each scan fails with a node error.
    final first = wallet.scan(startHeight: 1, blockCount: 10);
    final second = wallet.scan(startHeight: 5, blockCount: 20);
    await expectLater(first, throwsA(isA<EpicNodeException>()));
    await expectLater(second, throwsA(isA<EpicNodeException>()));
    await Future<void>.delayed(Duration.zero);

    expect(events, hasLength(4));
    expect(
      events[0],
      isA<EpicScanStarted>()
          .having((e) => e.startHeight, 'startHeight', 1)
          .having((e) => e.blockCount, 'blockCount', 10),
    );
    expect(
      events[1],
      isA<EpicScanFinished>()
          .having((e) => e.result, 'result', isNull)
          .having((e) => e.error, 'error', isA<EpicNodeException>())
          .having((e) => e.stackTrace, 'stackTrace', isNotNull),
    );
    expect(
      events[2],
      isA<EpicScanStarted>().having((e) => e.startHeight, 'startHeight', 5),
    );
    expect(events[3], isA<EpicScanFinished>());
  });

  test('close succeeds when the library has dropped the handle', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final events = <EpicWalletEvent>[];
    final done = Completer<void>();
    wallet.events.listen(events.add, onDone: done.complete);
    unwrapFfiResult(bindings.epic_wallet_close(wallet.nativeHandle));
    await wallet.close();
    await done.future;
    expect(events.last, isA<EpicWalletClosed>());
    // The directory is free.
    final reopened = await EpicWalletClient.open(
      config: testConfig(dir),
      password: 'pw',
    );
    await reopened.close();
  });

  test('a scan queued before close does not start', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final blocker = wallet.getBalance(refreshFromNode: false);
    final queuedScan = wallet.scan(startHeight: 1, blockCount: 10);
    final closing = wallet.close();
    await blocker;
    await expectLater(queuedScan, throwsA(isA<StateError>()));
    await closing;
  });

  test('close completes while an events listener is paused', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final seen = <EpicWalletEvent>[];
    final done = Completer<void>();
    final subscription = wallet.events.listen(seen.add, onDone: done.complete);
    addTearDown(subscription.cancel);
    subscription.pause();

    // A paused listener gets no done event, and close() must not wait for it.
    await wallet.close().timeout(const Duration(seconds: 10));
    expect(wallet.isClosed, isTrue);
    expect(done.isCompleted, isFalse);

    subscription.resume();
    await done.future.timeout(const Duration(seconds: 10));
    expect(seen.last, isA<EpicWalletClosed>());
  });

  test('close can be awaited from inside an await for body', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final scan = wallet
        .scan(startHeight: 1, blockCount: 10)
        .then<Object?>((r) => r, onError: (Object e) => e);
    final closed = Completer<void>();
    final loop = () async {
      await for (final event in wallet.events) {
        if (event is EpicScanFinished) {
          await wallet.close();
          closed.complete();
        }
      }
    }();
    await scan;
    await closed.future.timeout(const Duration(seconds: 10));
    await loop.timeout(const Duration(seconds: 10));
  });

  test('queued operations run in order and an error stays with its '
      'caller', () async {
    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final gate = Completer<void>();
    final order = <String>[];

    final first = wallet.runQueued(() async {
      await gate.future;
      order.add('first');
      return 1;
    });
    final second = wallet.runQueued<int>(() async {
      order.add('second');
      throw StateError('second failed');
    });
    final third = wallet.runQueued(() async {
      order.add('third');
      return 3;
    });
    final secondCheck = expectLater(second, throwsStateError);

    // Nothing behind the first operation may start before it finishes.
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(order, isEmpty);

    gate.complete();
    expect(await first, 1);
    await secondCheck;
    expect(await third, 3);
    expect(order, ['first', 'second', 'third']);

    // The queue is still usable after the failure.
    expect(await wallet.runQueued(() async => 4), 4);
  });
}

/// A local TCP server that counts connections and closes each one at once.
final class _CountingServer {
  _CountingServer._(this._socket) {
    _socket.listen((client) {
      connections++;
      client.destroy();
    });
    addTearDown(_socket.close);
  }

  static Future<_CountingServer> start() async => _CountingServer._(
    await ServerSocket.bind(InternetAddress.loopbackIPv4, 0),
  );

  final ServerSocket _socket;
  int connections = 0;

  String get url => 'http://127.0.0.1:${_socket.port}';

  /// Waits up to five seconds for more than [count] connections.
  Future<bool> waitAbove(int count) async {
    final deadline = DateTime.now().add(const Duration(seconds: 5));
    while (DateTime.now().isBefore(deadline)) {
      if (connections > count) return true;
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    return false;
  }
}
