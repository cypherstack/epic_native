// End-to-end test against a private EPIC chain (the node's usernet mode with
// its test miner) and an epic-wallet CLI wallet that owns the mined coins and
// runs a foreign API listener. It exercises what the in-process chain tests
// cannot: the HTTP node client against a populated chain, a payment the
// command line wallet starts and finalizes with Slatepacks, and a real HTTP
// send to its listener.
//
// A Slatepack this package starts is not given to the command line: its
// `receive` refuses every slate on this chain, its own included. A slate
// carries block header version 1, and once a test chain is past its third
// test hard fork (height 9) the command asks for 3. Mainnet and Floonet stay
// at 2, where the check does not apply. test/legacy_interop_test.dart
// covers that direction against flutter_libepic's library.
//
// Skipped unless EPIC_REGTEST_NODE_URL is set. The full environment:
//
//   EPIC_REGTEST_NODE_URL      node foreign API, e.g. http://127.0.0.1:23413
//   EPIC_REGTEST_PEER_URL      the CLI wallet's listener, e.g. http://127.0.0.1:23415
//   EPIC_REGTEST_CLI           path to the epic-wallet binary
//   EPIC_REGTEST_CLI_DIR       the CLI wallet's top-level directory
//   EPIC_REGTEST_CLI_HOME      HOME for the CLI, so it leaves ~/.epic alone
//   EPIC_REGTEST_CLI_PASSWORD  its password
//
// tool/regtest.sh sets all of this up from epic-node and epic-wallet sources.
library;

import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import 'support.dart';

final _env = Platform.environment;
final _nodeUrl = _env['EPIC_REGTEST_NODE_URL'];
final _peerUrl = _env['EPIC_REGTEST_PEER_URL'];
final _cli = _env['EPIC_REGTEST_CLI'];
final _cliDir = _env['EPIC_REGTEST_CLI_DIR'];
final _cliHome = _env['EPIC_REGTEST_CLI_HOME'];
final _cliPassword = _env['EPIC_REGTEST_CLI_PASSWORD'] ?? '';

final BigInt _epic = BigInt.from(1000000000);

Future<String> _cliRun(List<String> args) async {
  final result = await Process.run(
    _cli!,
    ['--usernet', '--top_level_dir', _cliDir!, '-p', _cliPassword, ...args],
    workingDirectory: _cliDir,
    environment: {'HOME': ?_cliHome},
  );
  if (result.exitCode != 0) {
    throw StateError(
      'epic-wallet ${args.join(' ')} failed (${result.exitCode}):\n'
      '${result.stdout}\n${result.stderr}',
    );
  }
  return '${result.stdout}';
}

Future<void> _waitUntil(
  Future<bool> Function() condition, {
  Duration timeout = const Duration(minutes: 3),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (!await condition()) {
    if (DateTime.now().isAfter(deadline)) throw StateError('timed out');
    await Future<void>.delayed(const Duration(seconds: 2));
  }
}

void main() {
  final nodeUrl = _nodeUrl;
  final peerUrl = _peerUrl;
  final skip = nodeUrl == null || nodeUrl.isEmpty || peerUrl == null
      ? 'set EPIC_REGTEST_NODE_URL and EPIC_REGTEST_PEER_URL (see tool/regtest.sh)'
      : null;

  test(
    'scan, Slatepack receive and HTTP send on a private chain',
    () async {
      final info = await EpicWalletClient.testNodeConnection(
        nodeUrl: nodeUrl!,
        network: EpicNetwork.userTesting,
      );
      expect(info.height, greaterThan(10), reason: 'the test miner has run');

      final dir = (await makeTempDir()).path;
      final wallet = await EpicWalletClient.create(
        config: EpicWalletConfig(
          walletDir: dir,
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
      expect((await wallet.getAddress()).publicKey, startsWith('x'));

      // Receive 5 EPIC from the CLI wallet by Slatepack: its first slate,
      // this library's answer, finalized and posted by the CLI.
      final s1File = File('$dir/s1.slatepack');
      await _cliRun([
        'send',
        '-m',
        'slatepack',
        '-d',
        s1File.path,
        '-c',
        '1',
        '5',
      ]);
      final s1 = await wallet.decodeSlatepack(s1File.readAsStringSync());
      expect(s1.content, EpicSlatepackContent.sendInitial);
      expect(s1.amount, BigInt.from(5) * _epic);
      final received = await wallet.receive(s1.slateJson);
      final s2 = await wallet.encodeSlatepack(
        received.slateJson,
        recipient: s1.sender,
      );
      final s2File = File('$dir/s2.slatepack')..writeAsStringSync(s2.armored);
      await _cliRun(['finalize', '-f', s2File.path]);

      await _waitUntil(() async {
        final b = await wallet.getBalance(minimumConfirmations: 1);
        return b.amountCurrentlySpendable >= BigInt.from(5) * _epic;
      });
      final incoming = (await wallet.getTransactions()).bySlateId(s1.slateId);
      expect(incoming?.type, EpicTxType.txReceived);
      expect(incoming?.confirmed, isTrue);

      // A real HTTP send to the CLI's listener.
      final sent = await wallet.send(
        EpicSendArgs(amount: _epic, minimumConfirmations: 1),
        address: peerUrl!,
      );
      expect(sent.amount, _epic);

      // The send confirms on the mined chain.
      await _waitUntil(() async {
        final txs = (await wallet.getTransactions()).transactions;
        final sends = txs.where((t) => t.type == EpicTxType.txSent).toList();
        return sends.length == 1 && sends.single.confirmed;
      });
      final balance = await wallet.getBalance(minimumConfirmations: 1);
      expect(balance.total, lessThan(BigInt.from(4) * _epic));
      expect(balance.amountCurrentlySpendable, greaterThan(BigInt.zero));
    },
    skip: skip,
    timeout: const Timeout(Duration(minutes: 15)),
  );
}
