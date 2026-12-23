// Opens wallets that flutter_libepic's own native library wrote. The
// fixtures were made by tool/legacy_fixture.dart with the Linux library
// flutter_libepic's dnix.lock names; each expected.json holds that library's
// answers about the wallet beside it.
library;

import 'dart:convert';
import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

import 'support.dart';

/// A copy of a fixture's wallet directory, and what the legacy library
/// said about it.
Future<({Directory dir, Map<String, Object?> expected})> _fixture(
  String name,
) async {
  final source = Directory('test/fixtures/$name');
  final dir = await makeTempDir();
  for (final entity in Directory(
    '${source.path}/wallet',
  ).listSync(recursive: true)) {
    final relative = entity.path.substring(source.path.length + 8);
    if (entity is Directory) {
      Directory('${dir.path}/$relative').createSync(recursive: true);
    } else if (entity is File) {
      File('${dir.path}/$relative').parent.createSync(recursive: true);
      entity.copySync('${dir.path}/$relative');
    }
  }
  final expected = jsonDecode(
    File('${source.path}/expected.json').readAsStringSync(),
  ) as Map<String, Object?>;
  return (dir: dir, expected: expected);
}

/// The legacy library reports balances as EPIC in a double.
BigInt _nano(Object? epic) => BigInt.from(((epic! as num) * 1e9).round());

void main() {
  test('a mainnet wallet created by flutter_libepic opens unchanged', () async {
    final (:dir, :expected) = await _fixture('legacy_empty');
    final seed = File('${dir.path}/wallet_data/wallet.seed');
    final seedBefore = seed.readAsBytesSync();

    final config = EpicWalletConfig(
      walletDir: dir.path,
      network: EpicNetwork.mainnet,
      nodeUrl: 'http://127.0.0.1:1',
      networkEnabled: false,
    );
    final password = expected['password']! as String;

    await expectLater(
      EpicWalletClient.open(config: config, password: 'not the password'),
      throwsA(isA<EpicInvalidPasswordException>()),
    );

    final wallet = await EpicWalletClient.open(
      config: config,
      password: password,
    );
    addTearDown(wallet.close);

    expect((await wallet.getAddress()).epicboxAddress, expected['address']);
    expect(await wallet.getMnemonic(password), expected['mnemonic']);
    final txs = await wallet.getTransactions(refreshFromNode: false);
    expect(txs.transactions, isEmpty);
    final balance = await wallet.getBalance(refreshFromNode: false);
    final legacy = expected['balances_min_conf_10']! as Map<String, Object?>;
    expect(balance.total, _nano(legacy['total']));
    expect(
      balance.amountCurrentlySpendable,
      _nano(legacy['amount_currently_spendable']),
    );

    await wallet.close();
    expect(seed.readAsBytesSync(), seedBefore);
    expect(Directory(dir.path).listSync().map((e) => p.basename(e.path)), [
      'wallet_data',
    ], reason: 'opening adds nothing beside what the legacy library wrote');
  });

  test('a wallet flutter_libepic used shows the same history and '
      'balances', () async {
    final (:dir, :expected) = await _fixture('legacy_history');
    final password = expected['password']! as String;
    final wallet = await EpicWalletClient.open(
      config: EpicWalletConfig(
        walletDir: dir.path,
        network: EpicNetwork.userTesting,
        nodeUrl: 'http://127.0.0.1:1',
        networkEnabled: false,
      ),
      password: password,
    );
    addTearDown(wallet.close);

    expect((await wallet.getAddress()).epicboxAddress, expected['address']);
    expect(await wallet.getMnemonic(password), expected['mnemonic']);

    // Every entry of the log, field by field, against the legacy library's
    // own JSON for it: two payments received, one sent over HTTP with a
    // note, one cancelled and one left unfinished.
    final legacyTxs = (expected['transactions']! as List)
        .cast<Map<String, Object?>>();
    expect(legacyTxs.map((t) => t['tx_type']), [
      'TxReceived',
      'TxReceived',
      'TxSent',
      'TxSentCancelled',
      'TxSent',
    ]);
    final txs = (await wallet.getTransactions(refreshFromNode: false))
        .transactions;
    expect(txs, hasLength(legacyTxs.length));
    DateTime? time(Object? text) =>
        text == null ? null : DateTime.parse(text as String);
    BigInt? amount(Object? text) =>
        text == null ? null : BigInt.parse(text as String);
    for (final (i, legacy) in legacyTxs.indexed) {
      final tx = txs[i];
      final reason = 'entry ${legacy['id']}';
      expect(tx.id, legacy['id'], reason: reason);
      expect(tx.parentKeyId, legacy['parent_key_id'], reason: reason);
      expect(tx.slateId, legacy['tx_slate_id'], reason: reason);
      expect(tx.type.wireName, legacy['tx_type'], reason: reason);
      expect(tx.address, legacy['address'], reason: reason);
      expect(tx.creationTime, time(legacy['creation_ts']), reason: reason);
      expect(
        tx.confirmationTime,
        time(legacy['confirmation_ts']),
        reason: reason,
      );
      expect(tx.confirmed, legacy['confirmed'], reason: reason);
      expect(tx.outputHeight, legacy['output_height'], reason: reason);
      expect(tx.numInputs, legacy['num_inputs'], reason: reason);
      expect(tx.numOutputs, legacy['num_outputs'], reason: reason);
      expect(
        tx.amountCredited,
        amount(legacy['amount_credited']),
        reason: reason,
      );
      expect(
        tx.amountDebited,
        amount(legacy['amount_debited']),
        reason: reason,
      );
      expect(tx.fee, amount(legacy['fee']), reason: reason);
      expect(tx.ttlCutoffHeight, legacy['ttl_cutoff_height'], reason: reason);
      expect(tx.storedTx, legacy['stored_tx'], reason: reason);
      expect(tx.kernelExcess, legacy['kernel_excess'], reason: reason);
      expect(
        tx.kernelLookupMinHeight,
        legacy['kernel_lookup_min_height'],
        reason: reason,
      );
      final legacyMessages =
          ((legacy['messages'] as Map<String, Object?>?)?['messages'] as List?)
              ?.cast<Map<String, Object?>>();
      expect(
        tx.messages
            ?.map(
              (m) => {
                'id': m.id,
                'public_key': m.publicKey,
                'message': m.message,
                'message_sig': m.messageSig,
              },
            )
            .toList(),
        legacyMessages,
        reason: reason,
      );
    }

    for (final minimumConfirmations in [1, 10]) {
      final legacy =
          expected['balances_min_conf_$minimumConfirmations']!
              as Map<String, Object?>;
      final balance = await wallet.getBalance(
        refreshFromNode: false,
        minimumConfirmations: minimumConfirmations,
      );
      expect(balance.lastConfirmedHeight, legacy['last_confirmed_height']);
      expect(balance.total, _nano(legacy['total']));
      expect(
        balance.amountAwaitingFinalization,
        _nano(legacy['amount_awaiting_finalization']),
      );
      expect(
        balance.amountAwaitingConfirmation,
        _nano(legacy['amount_awaiting_confirmation']),
      );
      expect(balance.amountImmature, _nano(legacy['amount_immature']));
      expect(
        balance.amountCurrentlySpendable,
        _nano(legacy['amount_currently_spendable']),
      );
      expect(balance.amountLocked, _nano(legacy['amount_locked']));
      expect(balance.amountLocked, greaterThan(BigInt.zero));
    }
  });
}
