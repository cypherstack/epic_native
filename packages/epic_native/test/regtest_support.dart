// What the tests on the private chain of tool/regtest.sh share: its
// environment and the command line wallet that owns the mined coins.
//
//   EPIC_REGTEST_NODE_URL      node foreign API, e.g. http://127.0.0.1:23413
//   EPIC_REGTEST_PEER_URL      the CLI wallet's listener, e.g. http://127.0.0.1:23415
//   EPIC_REGTEST_CLI           path to the epic-wallet binary
//   EPIC_REGTEST_CLI_DIR       the CLI wallet's directory
//   EPIC_REGTEST_CLI_HOME      HOME for the CLI, so it leaves ~/.epic alone
//   EPIC_REGTEST_CLI_PASSWORD  its password
//   EPIC_LEGACY_LIB            flutter_libepiccash's library for this host,
//                              for test/legacy_interop_test.dart
import 'dart:io';

final _env = Platform.environment;

/// The node of the private chain, or null when there is none.
final String? regtestNodeUrl = _nonEmpty('EPIC_REGTEST_NODE_URL');

/// The foreign API of the command line wallet's listener.
final String? regtestPeerUrl = _nonEmpty('EPIC_REGTEST_PEER_URL');

/// flutter_libepiccash's native library.
final String? legacyLibraryPath = _nonEmpty('EPIC_LEGACY_LIB');

/// What a new environment for a child process needs to reach the chain.
Map<String, String> get regtestEnvironment => {
  for (final MapEntry(:key, :value) in _env.entries)
    if (key.startsWith('EPIC_REGTEST_')) key: value,
};

String? _nonEmpty(String name) {
  final value = _env[name];
  return value == null || value.isEmpty ? null : value;
}

/// One EPIC in base units.
final BigInt epic = BigInt.from(100000000);

/// Runs the command line wallet in its own directory, where it finds its
/// configuration.
Future<String> cliRun(List<String> args) async {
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

var _files = 0;

/// Has the command line wallet start a payment of [amount] EPIC and returns
/// its slate.
Future<String> cliSend(Directory work, String amount) async {
  final file = File('${work.path}/from-cli-${_files++}.tx');
  await cliRun(['send', '-m', 'file', '-d', file.path, '-c', '1', amount]);
  return file.readAsStringSync();
}

/// Has the command line wallet finalize and post its payment with [answer].
Future<void> cliFinalize(Directory work, String answer) async {
  final file = File('${work.path}/to-cli-${_files++}.tx.response')
    ..writeAsStringSync(answer);
  await cliRun(['finalize', '-i', file.path]);
}

/// Has the command line wallet receive the payment [slate] starts and
/// returns its answer.
Future<String> cliReceive(Directory work, String slate) async {
  final file = File('${work.path}/to-cli-${_files++}.tx')
    ..writeAsStringSync(slate);
  await cliRun(['receive', '-i', file.path]);
  return File('${file.path}.response').readAsStringSync();
}

/// Waits until [condition] holds, looking every two seconds.
Future<void> waitFor(
  Future<bool> Function() condition, {
  Duration timeout = const Duration(minutes: 3),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (!await condition()) {
    if (DateTime.now().isAfter(deadline)) throw StateError('timed out');
    await Future<void>.delayed(const Duration(seconds: 2));
  }
}
