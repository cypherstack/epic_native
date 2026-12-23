import 'package:epic/epic.dart';
import 'package:test/test.dart';

void main() {
  group('units', () {
    test('formatEpic is exact', () {
      expect(formatEpic(BigInt.zero), '0');
      expect(formatEpic(BigInt.one), '0.000000001');
      expect(formatEpic(BigInt.from(1500000000)), '1.5');
      expect(formatEpic(BigInt.from(2000000000)), '2');
      expect(
        formatEpic(BigInt.parse('18446744073709551615')),
        '18446744073.709551615',
      );
      expect(formatEpic(BigInt.from(-1500000000)), '-1.5');
    });

    test('parseEpic is exact and strict', () {
      expect(parseEpic('0'), BigInt.zero);
      expect(parseEpic('1'), EpicUnits.base unitsPerEpic);
      expect(parseEpic(' 1.5 '), BigInt.from(1500000000));
      expect(parseEpic('0.000000001'), BigInt.one);
      expect(parseEpic('0.1'), BigInt.from(100000000));
      expect(
        parseEpic('18446744073.709551615'),
        BigInt.parse('18446744073709551615'),
      );
      for (final bad in [
        '',
        '.5',
        '1.',
        '-1',
        '1e3',
        '1,5',
        '0.0000000001',
        'abc',
      ]) {
        expect(() => parseEpic(bad), throwsFormatException, reason: bad);
      }
    });

    test('format and parse round trip', () {
      for (final n in [0, 1, 9, 10, 999999999, 1000000000, 123456789012345]) {
        final amount = BigInt.from(n);
        expect(parseEpic(formatEpic(amount)), amount);
      }
    });
  });

  group('error details', () {
    test('the slate id of a failed call', () {
      final error = EpicException.fromJson(
        12,
        '{"code":12,"message":"m","details":{"slate_id":"abc"}}',
      );
      expect(error, isA<EpicTransactionException>());
      expect(error.slateId, 'abc');
      expect(EpicException.fromJson(12, '{"message":"m"}').slateId, isNull);
    });

    test('a busy listener slot names the listener', () {
      final busy = EpicException.fromJson(
        18,
        '{"code":18,"message":"m","details":{"listener_id":4,"handle":2}}',
      );
      expect(busy, isA<EpicWalletBusyException>());
      busy as EpicWalletBusyException;
      expect(busy.listenerId, 4);
      expect(busy.walletDir, isNull);
      expect(busy.isScanInProgress, isFalse);

      final dir = EpicException.fromJson(
        18,
        '{"code":18,"message":"m","details":{"wallet_dir":"/w/wallet_data"}}',
      );
      dir as EpicWalletBusyException;
      expect(dir.listenerId, isNull);
      expect(dir.walletDir, '/w/wallet_data');
    });

    test('insufficient funds carry both amounts', () {
      final error = EpicException.fromJson(
        10,
        '{"code":10,"message":"m","details":'
        '{"required":2388952380,"available":2380952380}}',
      );
      error as EpicInsufficientFundsException;
      expect(error.required, BigInt.from(2388952380));
      expect(error.available, BigInt.from(2380952380));
    });
  });

  group('models', () {
    test('EpicWalletConfig.toJson matches config_json', () {
      const config = EpicWalletConfig(
        walletDir: '/w',
        network: EpicNetwork.floonet,
        nodeUrl: 'https://node.example.com:13413',
        nodeApiSecret: 's',
      );
      expect(config.toJson(), {
        'wallet_dir': '/w',
        'network': 1,
        'node_url': 'https://node.example.com:13413',
        'node_api_secret': 's',
        'network_enabled': true,
      });
    });

    test('EpicWalletConfig.networkEnabled', () {
      const off = EpicWalletConfig(
        walletDir: '/w',
        network: EpicNetwork.mainnet,
        nodeUrl: 'http://n',
        networkEnabled: false,
      );
      const on = EpicWalletConfig(
        walletDir: '/w',
        network: EpicNetwork.mainnet,
        nodeUrl: 'http://n',
      );
      expect(off.toJson()['network_enabled'], false);
      expect(on.networkEnabled, isTrue);
      expect(off, isNot(on));
      expect(off.hashCode, isNot(on.hashCode));
      expect(off.toString(), contains('networkEnabled: false'));
    });

    test('EpicWalletConfig.toString hides the secret', () {
      const config = EpicWalletConfig(
        walletDir: '/w',
        network: EpicNetwork.mainnet,
        nodeUrl: 'http://n',
        nodeApiSecret: 'hunter2',
      );
      expect(config.toString(), isNot(contains('hunter2')));
    });

    test('EpicNetwork values', () {
      expect(EpicNetwork.values.map((n) => n.value), [0, 1, 2, 3]);
      expect(EpicNetwork.fromValue(1), EpicNetwork.floonet);
      expect(EpicNetwork.fromValue(2), EpicNetwork.userTesting);
      expect(() => EpicNetwork.fromValue(9), throwsArgumentError);
      expect(EpicNetwork.mainnet.usesTestAddresses, isFalse);
      expect(EpicNetwork.floonet.usesTestAddresses, isTrue);
    });

    test('EpicBalance.fromJson reads BigInt amounts', () {
      final balance = EpicBalance.fromJson({
        'last_confirmed_height': 12,
        'minimum_confirmations': 10,
        'total': 60000000000,
        'amount_awaiting_finalization': 1,
        'amount_awaiting_confirmation': 2,
        'amount_immature': 3,
        'amount_currently_spendable': 4,
        'amount_locked': 5,
        'amount_reverted': 6,
        'refreshed_from_node': true,
      });
      expect(balance.total, BigInt.from(60000000000));
      expect(balance.spendable, BigInt.from(4));
      expect(balance.lastConfirmedHeight, 12);
      expect(balance.refreshedFromNode, isTrue);
      expect(
        balance,
        isNot(
          equals(
            EpicBalance.fromJson({
              'last_confirmed_height': 13,
              'minimum_confirmations': 10,
              'total': 60000000000,
              'amount_awaiting_finalization': 1,
              'amount_awaiting_confirmation': 2,
              'amount_immature': 3,
              'amount_currently_spendable': 4,
              'amount_locked': 5,
              'amount_reverted': 6,
              'refreshed_from_node': true,
            }),
          ),
        ),
      );
    });

    test('EpicScanResult.fromJson', () {
      final result = EpicScanResult.fromJson({
        'scanned_height': 1500,
        'tip_height': 30000,
      });
      expect(result.scannedHeight, 1500);
      expect(result.tipHeight, 30000);
      expect(
        result,
        const EpicScanResult(scannedHeight: 1500, tipHeight: 30000),
      );
      expect(
        result,
        isNot(const EpicScanResult(scannedHeight: 1501, tipHeight: 30000)),
      );
    });

    test('a missing key is a FormatException', () {
      expect(
        () => EpicScanResult.fromJson({'scanned_height': 1}),
        throwsFormatException,
      );
    });

    test('EpicAddressInfo.fromJson', () {
      const key = 'xmgEvZ4MCCGMJnRnNXKHBbHmSGWQchNr9uZpY5J1XXnsCjS7ZqLR';
      final info = EpicAddressInfo.fromJson({
        'epicbox_address': 'epicbox://$key',
        'public_key': key,
      });
      expect(info.epicboxAddress, 'epicbox://$key');
      expect(info.publicKey, key);
      expect(
        info,
        const EpicAddressInfo(epicboxAddress: 'epicbox://$key', publicKey: key),
      );
    });

    test('EpicAddressValidation reads both kinds', () {
      final epicbox = EpicAddressValidation.fromJson({
        'kind': 'epicbox',
        'address': 'epicbox://xkey@relay.example',
        'public_key': 'xkey',
      });
      expect(epicbox.kind, EpicAddressKind.epicbox);
      expect(epicbox.address, 'epicbox://xkey@relay.example');
      expect(epicbox.publicKey, 'xkey');

      final http = EpicAddressValidation.fromJson({
        'kind': 'http',
        'address': 'https://wallet.example:3415',
        'public_key': null,
      });
      expect(http.kind, EpicAddressKind.http);
      expect(http.publicKey, isNull);
      expect(http, isNot(epicbox));
    });

    test('EpicAddressValidation maps an unknown kind to unknown', () {
      expect(
        EpicAddressValidation.fromJson({
          'kind': 'carrier pigeon',
          'address': 'x',
        }).kind,
        EpicAddressKind.unknown,
      );
      expect(
        () => EpicAddressValidation.fromJson({'kind': 5, 'address': 'x'}),
        throwsFormatException,
      );
    });

    test('EpicListenerInfo.fromJson', () {
      expect(
        EpicListenerInfo.fromJson({'listener_id': 3, 'handle': 7}),
        const EpicListenerInfo(id: 3, walletHandle: 7),
      );
      expect(
        EpicListenerInfo.fromJson({'listener_id': null, 'handle': null}),
        isNull,
      );
      expect(
        () => EpicListenerInfo.fromJson({'listener_id': 3, 'handle': null}),
        throwsFormatException,
      );
    });

    test('EpicListenerStatus.parse', () {
      expect(EpicListenerStatus.parse('starting'), EpicListenerStatus.starting);
      expect(EpicListenerStatus.parse('running'), EpicListenerStatus.running);
      expect(EpicListenerStatus.parse('stopping'), EpicListenerStatus.stopping);
      expect(EpicListenerStatus.parse('exited'), EpicListenerStatus.exited);
      expect(EpicListenerStatus.parse('napping'), EpicListenerStatus.exited);
    });

    test('EpicListenerStop.fromJson', () {
      final stop = EpicListenerStop.fromJson({'stopped': true, 'error': null});
      expect(stop.stopped, isTrue);
      expect(stop.error, isNull);
      final failed = EpicListenerStop.fromJson({
        'stopped': true,
        'error': 'Failed to start epicbox subscriber',
      });
      expect(failed.error, contains('subscriber'));
      expect(failed, isNot(stop));
      expect(
        () => EpicListenerStop.fromJson({'error': null}),
        throwsFormatException,
      );
    });
  });
}
