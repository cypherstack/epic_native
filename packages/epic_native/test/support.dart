import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

/// A fresh temporary directory that is deleted when the current test ends.
Future<Directory> makeTempDir([String prefix = 'epic_test_']) async {
  final dir = await Directory.systemTemp.createTemp(prefix);
  addTearDown(() async {
    try {
      await dir.delete(recursive: true);
    } on FileSystemException {
      // Best effort; the system temp directory is cleaned up anyway.
    }
  });
  return dir;
}

/// A configuration for a wallet in [dir]. The node URL points at a port
/// nothing listens on, so a call that needs a node fails fast.
EpicWalletConfig testConfig(
  Directory dir, {
  EpicNetwork network = EpicNetwork.automatedTesting,
}) {
  return EpicWalletConfig(
    walletDir: dir.path,
    network: network,
    nodeUrl: 'http://127.0.0.1:1',
  );
}

/// Creates a wallet and closes it when the current test ends.
Future<EpicWalletClient> createTestWallet(
  Directory dir, {
  EpicNetwork network = EpicNetwork.automatedTesting,
  String? mnemonic,
  String password = 'pw',
}) async {
  final wallet = await EpicWalletClient.create(
    config: testConfig(dir, network: network),
    mnemonic: mnemonic,
    password: password,
  );
  addTearDown(wallet.close);
  return wallet;
}

/// A valid 12-word phrase (all zero entropy).
const String knownMnemonic =
    'abandon abandon abandon abandon abandon abandon '
    'abandon abandon abandon abandon abandon about';
