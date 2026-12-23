// Writes the wallets of test/fixtures with flutter_libepiccash's own native
// library, so test/legacy_wallet_test.dart can show that this package opens
// what that library wrote. Run it with plain `dart`, which starts no build
// hook:
//
//   dart tool/legacy_fixture.dart <libepic_cash_wallet.so> empty <out dir>
//   dart tool/legacy_fixture.dart <libepic_cash_wallet.so> history <out dir>
//
// The library is built from flutter_libepiccash's rust directory at the
// commit Stack Wallet pins (cargo build --release --locked).
//
// `empty` creates a mainnet wallet the way Stack Wallet does and records its
// address. `history` needs the private chain of tool/regtest.sh, which runs
// this mode when EPIC_LEGACY_LIB and EPIC_LEGACY_FIXTURE_OUT are set: the
// wallet receives two payments from the command line wallet, sends one back
// as a slate, cancels a send and leaves another one unfinished.
//
// Each mode writes <out dir>/wallet, the wallet directory, and
// <out dir>/expected.json, the library's own answers about it. A wallet
// stays open until the process ends, so each run writes one wallet.
import 'dart:convert';
import 'dart:io';

import 'src/legacy_library.dart';

const _password = 'legacy fixture password';

final _env = Platform.environment;

/// Runs the command line wallet of the private chain in its own directory,
/// where it finds its configuration.
Future<String> _cli(List<String> args) async {
  final dir = _env['EPIC_REGTEST_CLI_DIR']!;
  final result = await Process.run(
    _env['EPIC_REGTEST_CLI']!,
    ['--usernet', '-p', _env['EPIC_REGTEST_CLI_PASSWORD'] ?? '', ...args],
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

Future<void> _waitUntil(bool Function() condition) async {
  final deadline = DateTime.now().add(const Duration(minutes: 5));
  while (!condition()) {
    if (DateTime.now().isAfter(deadline)) throw StateError('timed out');
    await Future<void>.delayed(const Duration(seconds: 2));
  }
}

Future<void> main(List<String> args) async {
  if (args.length != 3 || !const ['empty', 'history'].contains(args[1])) {
    stderr.writeln(
      'usage: dart tool/legacy_fixture.dart <libepic_cash_wallet.so> '
      'empty|history <out dir>',
    );
    exit(64);
  }
  final legacy = LegacyEpic(args[0]);
  final history = args[1] == 'history';
  final out = Directory(args[2]);
  if (out.existsSync()) {
    stderr.writeln('${out.path} exists already');
    exit(1);
  }
  final walletDir = Directory('${out.path}/wallet')
    ..createSync(recursive: true);
  final chain = history ? 'usertesting' : 'mainnet';
  final config = LegacyEpic.config(
    walletDir: walletDir.path,
    nodeUrl: history ? _env['EPIC_REGTEST_NODE_URL']! : 'http://127.0.0.1:1',
    chain: chain,
  );

  final mnemonic = legacy.newMnemonic();
  final wallet = legacy.createWallet(config, mnemonic, _password);
  final address = legacy.address(wallet);

  if (history) {
    final work = Directory.systemTemp.createTempSync('epic_legacy_fixture_');
    try {
      bool settled() => legacy
          .transactions(wallet, refresh: true)
          .every(
            (t) =>
                t['confirmed'] == true || '${t['tx_type']}'.contains('Cancel'),
          );

      // Two payments from the command line wallet, each carried as slate
      // files: its slate, this wallet's answer, its finalize.
      for (final amount in ['5', '3']) {
        final first = File('${work.path}/in-$amount.tx');
        await _cli(['send', '-m', 'file', '-d', first.path, '-c', '1', amount]);
        final answer = File('${first.path}.response')
          ..writeAsStringSync(legacy.receive(wallet, first.readAsStringSync()));
        await _cli(['finalize', '-i', answer.path]);
      }
      await _waitUntil(settled);

      // One payment back, with a note. The library's send to an http
      // address fails with "Node not synchronized" on every chain, so this
      // one is carried as slate files too.
      final back = File('${work.path}/out.tx')
        ..writeAsStringSync(
          legacy.createSlate(
            wallet,
            amount: 100000000,
            note: 'a note from flutter_libepiccash',
          ),
        );
      await _cli(['receive', '-i', back.path]);
      legacy.finalize(wallet, File('${back.path}.response').readAsStringSync());
      await _waitUntil(settled);

      // A send that is cancelled, then one that stays unfinished and keeps
      // its input locked.
      final cancelled = legacy.createSlate(
        wallet,
        amount: 50000000,
        note: 'cancelled',
      );
      legacy.cancel(
        wallet,
        (jsonDecode(cancelled) as Map<String, Object?>)['id']! as String,
      );
      legacy.createSlate(wallet, amount: 25000000, note: 'unfinished');
      // One more look at the chain, so the stored state is settled.
      legacy.balances(wallet, refresh: true, minimumConfirmations: 1);
    } finally {
      work.deleteSync(recursive: true);
    }
  }

  // The library moves its write-ahead log into the database file whenever
  // it opens a wallet. Opening this one once more leaves the files as a
  // wallet that was started again has them.
  legacy.openWallet(config, _password);

  File('${out.path}/expected.json').writeAsStringSync(
    '${const JsonEncoder.withIndent('  ').convert({'written_by': 'flutter_libepiccash ${File(args[0]).uri.pathSegments.last}', 'chain': chain, 'password': _password, 'mnemonic': mnemonic, 'address': address, 'balances_min_conf_1': legacy.balances(wallet, refresh: false, minimumConfirmations: 1), 'balances_min_conf_10': legacy.balances(wallet, refresh: false, minimumConfirmations: 10), 'transactions': legacy.transactions(wallet, refresh: false)})}\n',
  );
  stdout.writeln('wrote ${out.path}');
  // The library has no call that closes a wallet; ending the process does.
  exit(0);
}
