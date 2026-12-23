// Pays between a wallet of this package and a wallet that flutter_libepic's
// own native library runs, in both directions, with the Slatepacks two
// Stack Wallet users would pass to each other. It needs the private chain
// of tool/regtest.sh and EPIC_LEGACY_LIB, the path of flutter_libepic's
// library for this host. Skipped without them.
library;

import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import '../tool/src/legacy_library.dart';
import 'support.dart';

final _env = Platform.environment;
final _nodeUrl = _env['EPIC_REGTEST_NODE_URL'];
final _legacyLib = _env['EPIC_LEGACY_LIB'];

final BigInt _epic = BigInt.from(1000000000);

Future<String> _cliRun(List<String> args) async {
  final dir = _env['EPIC_REGTEST_CLI_DIR']!;
  final result = await Process.run(
    _env['EPIC_REGTEST_CLI']!,
    [
      '--usernet',
      '--top_level_dir',
      dir,
      '-p',
      _env['EPIC_REGTEST_CLI_PASSWORD'] ?? '',
      ...args,
    ],
    workingDirectory: dir,
    environment: {'HOME': ?_env['EPIC_REGTEST_CLI_HOME']},
  );
  if (result.exitCode != 0) {
    throw StateError(
      'epic-wallet ${args.join(' ')} failed (${result.exitCode}):\n'
      '${result.stdout}\n${result.stderr}',
    );
  }
  return '${result.stdout}';
}

/// Has the command line wallet start a payment of [amount] EPIC and returns
/// its first Slatepack.
Future<String> _cliSend(Directory work, String amount) async {
  final file = File('${work.path}/from_cli.slatepack');
  if (file.existsSync()) file.deleteSync();
  await _cliRun([
    'send',
    '-m',
    'slatepack',
    '-d',
    file.path,
    '-c',
    '1',
    amount,
  ]);
  return file.readAsStringSync();
}

Future<void> _cliFinalize(Directory work, String answer) async {
  final file = File('${work.path}/to_cli.slatepack')..writeAsStringSync(answer);
  await _cliRun(['finalize', '-f', file.path]);
}

Future<void> _waitUntil(Future<bool> Function() condition) async {
  final deadline = DateTime.now().add(const Duration(minutes: 3));
  while (!await condition()) {
    if (DateTime.now().isAfter(deadline)) throw StateError('timed out');
    await Future<void>.delayed(const Duration(seconds: 2));
  }
}

void main() {
  final nodeUrl = _nodeUrl;
  final legacyLib = _legacyLib;
  final skip = nodeUrl == null || nodeUrl.isEmpty || legacyLib == null
      ? 'set EPIC_LEGACY_LIB and run through tool/regtest.sh'
      : null;

  test(
    'payments between this package and flutter_libepic, both directions',
    () async {
      final work = await makeTempDir();
      final legacy = LegacyEpic(legacyLib!);
      final legacyDir = await makeTempDir();
      final old = legacy.createWallet(
        LegacyEpic.config(
          walletDir: legacyDir.path,
          nodeUrl: nodeUrl!,
          chain: 'usertesting',
        ),
        legacy.newMnemonic(),
        'legacy',
      );

      final wallet = await EpicWalletClient.create(
        config: EpicWalletConfig(
          walletDir: (await makeTempDir()).path,
          network: EpicNetwork.userTesting,
          nodeUrl: nodeUrl,
        ),
        password: 'new',
      );
      addTearDown(wallet.close);

      // Five EPIC for each from the command line wallet.
      final forNew = await wallet.decodeSlatepack(await _cliSend(work, '5'));
      final received = await wallet.receive(forNew.slateJson);
      await _cliFinalize(
        work,
        (await wallet.encodeSlatepack(received.slateJson)).armored,
      );
      await _cliFinalize(
        work,
        legacy.receiveSlatepack(old, await _cliSend(work, '5')),
      );

      double oldSpendable() =>
          legacy.balances(
                old,
                refresh: true,
                minimumConfirmations: 1,
              )['amount_currently_spendable']!
              as double;
      await _waitUntil(() async {
        final b = await wallet.getBalance(minimumConfirmations: 1);
        return b.amountCurrentlySpendable >= BigInt.from(5) * _epic &&
            oldSpendable() >= 5;
      });

      // One EPIC from this package to flutter_libepic.
      final init = await wallet.initSend(
        EpicSendArgs(
          amount: _epic,
          minimumConfirmations: 1,
          message: 'from the new package',
        ),
      );
      final answer = legacy.receiveSlatepack(
        old,
        (await wallet.encodeSlatepack(init.slateJson)).armored,
      );
      final response = await wallet.decodeSlatepack(answer);
      expect(response.content, EpicSlatepackContent.sendResponse);
      expect(response.slateId, init.slateId);
      final finalized = await wallet.finalize(response.slateJson);
      expect(finalized.posted, isTrue);

      // Two EPIC from flutter_libepic to this package.
      final offer = await wallet.decodeSlatepack(
        legacy.encodeSlatepack(
          old,
          legacy.initSend(
            old,
            amount: 2000000000,
            message: 'from flutter_libepic',
          ),
        ),
      );
      expect(offer.content, EpicSlatepackContent.sendInitial);
      expect(offer.amount, BigInt.from(2) * _epic);
      final accepted = await wallet.receive(offer.slateJson);
      legacy.finalizeSlatepack(
        old,
        (await wallet.encodeSlatepack(accepted.slateJson)).armored,
      );

      // Both payments confirm, and each side's log shows both.
      Map<String, Object?>? oldEntry(String slateId) => legacy
          .transactions(old, refresh: true)
          .where((t) => t['tx_slate_id'] == slateId)
          .firstOrNull;
      await _waitUntil(() async {
        final txs = await wallet.getTransactions();
        return txs.bySlateId(init.slateId)?.confirmed == true &&
            txs.bySlateId(offer.slateId)?.confirmed == true &&
            oldEntry(init.slateId)?['confirmed'] == true &&
            oldEntry(offer.slateId)?['confirmed'] == true;
      });

      final txs = await wallet.getTransactions();
      final sent = txs.bySlateId(init.slateId)!;
      expect(sent.type, EpicTxType.txSent);
      final incoming = txs.bySlateId(offer.slateId)!;
      expect(incoming.type, EpicTxType.txReceived);
      expect(incoming.amountCredited, BigInt.from(2) * _epic);
      expect(
        incoming.messages?.map((m) => m.message),
        contains('from flutter_libepic'),
      );

      final oldReceived = oldEntry(init.slateId)!;
      expect(oldReceived['tx_type'], 'TxReceived');
      expect(oldReceived['amount_credited'], '1000000000');
      expect('${oldReceived['messages']}', contains('from the new package'));
      expect(oldEntry(offer.slateId)!['tx_type'], 'TxSent');

      final balance = await wallet.getBalance(minimumConfirmations: 1);
      expect(balance.total, BigInt.from(6) * _epic - sent.fee!);
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 15)),
  );
}
