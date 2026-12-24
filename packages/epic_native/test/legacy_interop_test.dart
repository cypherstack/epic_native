// Pays between a wallet of this package and a wallet that flutter_libepiccash's
// own native library runs, in both directions, as the slates two Stack
// Wallet users would pass to each other and over an Epicbox server. Then
// takes over a wallet that library wrote and used. It needs the private
// chain of tool/regtest.sh and EPIC_LEGACY_LIB, the path of
// flutter_libepiccash's library for this host. Skipped without them.
library;

import 'dart:convert';
import 'dart:io';
import 'dart:isolate';

import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import '../tool/src/legacy_library.dart';
import 'chain_support.dart' show EpicboxStandIn;
import 'regtest_support.dart';
import 'support.dart';

/// A wallet that flutter_libepiccash's library runs. Every call goes through
/// another isolate: the library's calls block, and this isolate has to keep
/// serving the Epicbox server of the test.
class _Legacy {
  _Legacy._(this._path, this._wallet);

  final String _path;
  final String _wallet;

  static Future<_Legacy> create(String path, String nodeUrl) async {
    final dir = (await makeTempDir()).path;
    final wallet = await Isolate.run(() {
      final legacy = LegacyEpic(path);
      return legacy.createWallet(
        LegacyEpic.config(
          walletDir: dir,
          nodeUrl: nodeUrl,
          chain: 'usertesting',
        ),
        legacy.newMnemonic(),
        'legacy',
      );
    });
    return _Legacy._(path, wallet);
  }

  Future<T> _run<T>(T Function(LegacyEpic legacy, String wallet) body) {
    final path = _path;
    final wallet = _wallet;
    return Isolate.run(() => body(LegacyEpic(path), wallet));
  }

  Future<String> address() => _run((l, w) => l.address(w));

  Future<String> receive(String slate) => _run((l, w) => l.receive(w, slate));

  Future<String> finalize(String slate) => _run((l, w) => l.finalize(w, slate));

  Future<String> createSlate(int amount, String note) =>
      _run((l, w) => l.createSlate(w, amount: amount, note: note));

  Future<String> sendEpicbox(int amount, String address, String config) => _run(
    (l, w) => l.sendEpicbox(
      w,
      amount: amount,
      address: address,
      epicboxConfig: config,
      note: 'legacy over epicbox',
    ),
  );

  Future<String> sendHttp(int amount, String url) =>
      _run((l, w) => l.sendHttp(w, amount: amount, url: url));

  Future<void> startListener(String config) =>
      _run((l, w) => l.startListener(w, config));

  Future<double> spendable() => _run(
    (l, w) =>
        l.balances(
              w,
              refresh: true,
              minimumConfirmations: 1,
            )['amount_currently_spendable']!
            as double,
  );

  Future<Map<String, Object?>?> entry(String slateId) => _run(
    (l, w) => l
        .transactions(w, refresh: true)
        .where((t) => t['tx_slate_id'] == slateId)
        .firstOrNull,
  );
}

String _idOf(String slateJson) =>
    (jsonDecode(slateJson) as Map<String, Object?>)['id']! as String;

void main() {
  final nodeUrl = regtestNodeUrl;
  final legacyLib = legacyLibraryPath;
  final skip = nodeUrl == null || legacyLib == null
      ? 'set EPIC_LEGACY_LIB and run through tool/regtest.sh'
      : null;

  Future<EpicWalletClient> newWallet() async {
    final wallet = await EpicWalletClient.create(
      config: EpicWalletConfig(
        walletDir: (await makeTempDir()).path,
        network: EpicNetwork.userTesting,
        nodeUrl: nodeUrl!,
      ),
      password: 'new',
    );
    addTearDown(wallet.close);
    return wallet;
  }

  /// Five EPIC for each from the command line wallet, confirmed.
  Future<void> fund(EpicWalletClient wallet, _Legacy old) async {
    final work = await makeTempDir();
    final received = await wallet.receive(await cliSend(work, '5'));
    await cliFinalize(work, received.slateJson);
    await cliFinalize(work, await old.receive(await cliSend(work, '5')));
    await waitFor(() async {
      final b = await wallet.getBalance(minimumConfirmations: 1);
      return b.amountCurrentlySpendable >= BigInt.from(5) * epic &&
          await old.spendable() >= 5;
    });
  }

  test(
    'payments between this package and flutter_libepiccash as slates',
    () async {
      final old = await _Legacy.create(legacyLib!, nodeUrl!);
      final wallet = await newWallet();
      await fund(wallet, old);

      // One EPIC from this package to flutter_libepiccash.
      final init = await wallet.initSend(
        EpicSendArgs(
          amount: epic,
          minimumConfirmations: 1,
          message: 'from the new package',
        ),
      );
      final finalized = await wallet.finalize(
        await old.receive(init.slateJson),
      );
      expect(finalized.posted, isTrue);
      expect(finalized.slate.slateId, init.slateId);

      // Two EPIC from flutter_libepiccash to this package.
      final offer = await old.createSlate(
        200000000,
        'from flutter_libepiccash',
      );
      final offerId = _idOf(offer);
      final accepted = await wallet.receive(offer);
      expect(accepted.slateId, offerId);
      expect(accepted.amount, BigInt.two * epic);
      await old.finalize(accepted.slateJson);

      // Both payments confirm, and each side's log shows both.
      await waitFor(() async {
        final txs = await wallet.getTransactions();
        return txs.bySlateId(init.slateId)?.confirmed == true &&
            txs.bySlateId(offerId)?.confirmed == true &&
            (await old.entry(init.slateId))?['confirmed'] == true &&
            (await old.entry(offerId))?['confirmed'] == true;
      });

      final txs = await wallet.getTransactions();
      final sent = txs.bySlateId(init.slateId)!;
      expect(sent.type, EpicTxType.txSent);
      final incoming = txs.bySlateId(offerId)!;
      expect(incoming.type, EpicTxType.txReceived);
      expect(incoming.amountCredited, BigInt.two * epic);
      expect(
        incoming.messages?.map((m) => m.message),
        contains('from flutter_libepiccash'),
      );

      final oldReceived = (await old.entry(init.slateId))!;
      expect(oldReceived['tx_type'], 'TxReceived');
      expect(oldReceived['amount_credited'], '100000000');
      expect('${oldReceived['messages']}', contains('from the new package'));
      expect((await old.entry(offerId))!['tx_type'], 'TxSent');

      final balance = await wallet.getBalance(minimumConfirmations: 1);
      expect(balance.total, BigInt.from(6) * epic - sent.fee!);

      // flutter_libepiccash tells epic-wallet that its node is not synced,
      // and epic-wallet's HTTP sender sends nothing then: its send to an
      // http address fails on every chain. This package's arrives
      // (test/regtest_test.dart).
      await expectLater(
        old.sendHttp(50000000, regtestPeerUrl!),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            contains('Node not synchronized'),
          ),
        ),
      );
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 15)),
  );

  test(
    'payments between this package and flutter_libepiccash over Epicbox',
    () async {
      final old = await _Legacy.create(legacyLib!, nodeUrl!);
      final wallet = await newWallet();
      await fund(wallet, old);

      // Both wallets listen on one Epicbox server.
      // A separate, local Epicbox implementation can check our wire
      // protocol. Keep both wallets on loopback in either case.
      final port = Platform.environment['EPIC_REGTEST_EPICBOX_PORT'];
      final box = port == null
          ? (await EpicboxStandIn.start()).server
          : EpicboxServer(
              domain: '127.0.0.1',
              port: int.parse(port),
              secure: false,
            );
      final legacyConfig = LegacyEpic.epicboxConfig(
        domain: '127.0.0.1',
        port: box.effectivePort,
        unsecure: true,
      );
      await old.startListener(legacyConfig);
      final listener = await wallet.startListener(epicboxServer: box);
      final oldKey = (await old.address()).split('@').first;
      expect(
        await EpicWalletClient.validateAddress(
          box.addressOf(oldKey),
          EpicNetwork.userTesting,
        ),
        isA<EpicAddressValidation>().having(
          (v) => v.publicKey,
          'publicKey',
          oldKey,
        ),
      );

      // One EPIC from this package to flutter_libepiccash's address.
      final sent = await wallet.send(
        EpicSendArgs(
          amount: epic,
          minimumConfirmations: 1,
          message: 'new over epicbox',
        ),
        address: box.addressOf(oldKey),
        epicboxServer: box,
      );
      await waitFor(
        () async =>
            (await wallet.getTransactions())
                .bySlateId(sent.slateId)
                ?.confirmed ==
            true,
      );
      final oldReceived = (await old.entry(sent.slateId))!;
      expect(oldReceived['tx_type'], 'TxReceived');
      expect(oldReceived['amount_credited'], '100000000');
      expect('${oldReceived['messages']}', contains('new over epicbox'));

      // Two EPIC from flutter_libepiccash to this package's address.
      final offer = await old.sendEpicbox(
        200000000,
        listener.address,
        legacyConfig,
      );
      final offerId = _idOf(offer);
      await waitFor(() async {
        final txs = await wallet.getTransactions();
        return txs.bySlateId(offerId)?.confirmed == true &&
            (await old.entry(offerId))?['confirmed'] == true;
      });
      final incoming = (await wallet.getTransactions()).bySlateId(offerId)!;
      expect(incoming.type, EpicTxType.txReceived);
      expect(incoming.amountCredited, BigInt.two * epic);
      expect(
        incoming.messages?.map((m) => m.message),
        contains('legacy over epicbox'),
      );
      expect((await old.entry(offerId))!['tx_type'], 'TxSent');

      final stop = await EpicWalletClient.stopListener(listener.id);
      expect(stop.error, isNull);
      final ours = (await wallet.getTransactions()).bySlateId(sent.slateId)!;
      final balance = await wallet.getBalance(minimumConfirmations: 1);
      expect(balance.total, BigInt.from(6) * epic - ours.fee!);
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 15)),
  );

  test(
    'a wallet flutter_libepiccash wrote and used keeps working here',
    () async {
      // tool/legacy_fixture.dart in a process of its own: the library keeps
      // a wallet open until its process ends.
      final out = '${(await makeTempDir()).path}/fixture';
      final made = await Process.run(Platform.resolvedExecutable, [
        'tool/legacy_fixture.dart',
        legacyLib!,
        'history',
        out,
      ], environment: regtestEnvironment);
      expect(made.exitCode, 0, reason: '${made.stdout}\n${made.stderr}');
      final expected = jsonDecode(
        File('$out/expected.json').readAsStringSync(),
      ) as Map<String, Object?>;
      final password = expected['password']! as String;

      final wallet = await EpicWalletClient.open(
        config: EpicWalletConfig(
          walletDir: '$out/wallet',
          network: EpicNetwork.userTesting,
          nodeUrl: nodeUrl!,
        ),
        password: password,
      );
      addTearDown(wallet.close);
      expect(
        (await wallet.getAddress()).addressOn(EpicboxServer()),
        expected['address'],
      );

      // What the library said about the wallet, from the wallet's own data
      // and again after a look at the chain.
      final legacyTxs = (expected['transactions']! as List)
          .cast<Map<String, Object?>>();
      final legacyBalance =
          expected['balances_min_conf_1']! as Map<String, Object?>;
      BigInt base(Object? amount) =>
          BigInt.from(((amount! as num) * 1e8).round());
      for (final refresh in [false, true]) {
        final txs = (await wallet.getTransactions(refreshFromNode: refresh))
            .transactions;
        expect(
          txs.map((t) => (t.slateId, t.type.wireName, t.confirmed)),
          legacyTxs.map(
            (t) => (t['tx_slate_id'], t['tx_type'], t['confirmed']),
          ),
          reason: 'refresh: $refresh',
        );
        final balance = await wallet.getBalance(
          refreshFromNode: refresh,
          minimumConfirmations: 1,
        );
        expect(balance.total, base(legacyBalance['total']));
        expect(balance.amountLocked, base(legacyBalance['amount_locked']));
        expect(
          balance.amountCurrentlySpendable,
          base(legacyBalance['amount_currently_spendable']),
        );
      }

      // The send the library left unfinished is cancelled here, which
      // frees its input.
      final unfinished = legacyTxs.last['tx_slate_id']! as String;
      await wallet.cancelTransaction(slateId: unfinished);
      final freed = await wallet.getBalance(
        refreshFromNode: false,
        minimumConfirmations: 1,
      );
      expect(freed.amountLocked, BigInt.zero);
      expect(freed.amountCurrentlySpendable, freed.total);

      // The wallet pays the command line wallet and is paid by it.
      final work = await makeTempDir();
      final init = await wallet.initSend(
        EpicSendArgs(amount: epic, minimumConfirmations: 1),
      );
      final finalized = await wallet.finalize(
        await cliReceive(work, init.slateJson),
      );
      expect(finalized.posted, isTrue);
      final received = await wallet.receive(await cliSend(work, '2'));
      await cliFinalize(work, received.slateJson);
      await waitFor(() async {
        final txs = await wallet.getTransactions();
        return txs.bySlateId(init.slateId)?.confirmed == true &&
            txs.bySlateId(received.slateId)?.confirmed == true;
      });
      final fee = (await wallet.getTransactions())
          .bySlateId(init.slateId)!
          .fee!;
      final after = await wallet.getBalance(minimumConfirmations: 1);
      expect(after.total, freed.total - epic - fee + BigInt.two * epic);
      expect(after.amountLocked, BigInt.zero);
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 15)),
  );
}
