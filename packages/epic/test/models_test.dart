import 'package:epic/epic.dart';
import 'package:test/test.dart';

void main() {
  group('units', () {
    test('formatEpic is exact', () {
      expect(formatEpic(BigInt.zero), '0');
      expect(formatEpic(BigInt.one), '0.00000001');
      expect(formatEpic(BigInt.from(150000000)), '1.5');
      expect(formatEpic(BigInt.from(200000000)), '2');
      expect(
        formatEpic(BigInt.parse('18446744073709551615')),
        '184467440737.09551615',
      );
      expect(formatEpic(BigInt.from(-150000000)), '-1.5');
    });

    test('parseEpic is exact and strict', () {
      expect(parseEpic('0'), BigInt.zero);
      expect(parseEpic('1'), EpicUnits.baseUnitsPerEpic);
      expect(
        EpicUnits.baseUnitsPerEpic,
        BigInt.from(10).pow(EpicUnits.decimals),
      );
      expect(parseEpic(' 1.5 '), BigInt.from(150000000));
      expect(parseEpic('0.00000001'), BigInt.one);
      expect(parseEpic('0.1'), BigInt.from(10000000));
      expect(
        parseEpic('184467440737.09551615'),
        BigInt.parse('18446744073709551615'),
      );
      for (final bad in [
        '',
        '.5',
        '1.',
        '-1',
        '1e3',
        '1,5',
        '0.000000001',
        'abc',
      ]) {
        expect(() => parseEpic(bad), throwsFormatException, reason: bad);
      }
    });

    test('format and parse round trip', () {
      for (final n in [0, 1, 9, 10, 99999999, 100000000, 123456789012345]) {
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
        '{"required":1458720000,"available":1457920000}}',
      );
      error as EpicInsufficientFundsException;
      expect(error.required, BigInt.from(1458720000));
      expect(error.available, BigInt.from(1457920000));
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
      const key = 'esXZjUUQRfTRPVkZtYVFYqL5V7s9LEm1CZtvU9JhsQwQmW2KDV5s';
      final info = EpicAddressInfo.fromJson({'public_key': key, 'index': 2});
      expect(info.publicKey, key);
      expect(info.index, 2);
      expect(info, const EpicAddressInfo(publicKey: key, index: 2));
      expect(info, isNot(const EpicAddressInfo(publicKey: key, index: 0)));
      expect(info.addressOn(EpicboxServer()), '$key@epicbox.epiccash.com');
      expect(
        info.addressOn(EpicboxServer(domain: 'box.example', port: 8443)),
        '$key@box.example:8443',
      );
      expect(
        () => EpicAddressInfo.fromJson({'public_key': key}),
        throwsFormatException,
      );
    });

    test('EpicboxServer defaults and addresses', () {
      final public = EpicboxServer();
      expect(public.domain, isNull);
      expect(public.port, isNull);
      expect(public.secure, isTrue);
      expect(public.effectiveDomain, 'epicbox.epiccash.com');
      expect(public.effectivePort, 443);
      expect(public.addressOf('key'), 'key@epicbox.epiccash.com');
      expect('$public', 'EpicboxServer(wss://epicbox.epiccash.com:443)');

      final plain = EpicboxServer(domain: 'box.example', secure: false);
      expect(plain.effectivePort, 80);
      // epic-wallet leaves out only port 443.
      expect(plain.addressOf('key'), 'key@box.example:80');
      expect(
        EpicboxServer(domain: ' ', port: 443).addressOf('key'),
        'key@epicbox.epiccash.com',
      );
      expect(plain, EpicboxServer(domain: 'box.example', secure: false));
      expect(
        plain.hashCode,
        EpicboxServer(domain: 'box.example', secure: false).hashCode,
      );
      expect(plain, isNot(EpicboxServer(domain: 'box.example')));
      for (final bad in [0, -1, 65536]) {
        expect(() => EpicboxServer(port: bad), throwsArgumentError);
      }
    });

    test('EpicAddressValidation reads both kinds', () {
      final epicbox = EpicAddressValidation.fromJson({
        'kind': 'epicbox',
        'address': 'key@box.example:8443',
        'public_key': 'key',
        'domain': 'box.example',
        'port': 8443,
      });
      expect(epicbox.kind, EpicAddressKind.epicbox);
      expect(epicbox.address, 'key@box.example:8443');
      expect(epicbox.publicKey, 'key');
      expect(epicbox.domain, 'box.example');
      expect(epicbox.port, 8443);

      final http = EpicAddressValidation.fromJson({
        'kind': 'http',
        'address': 'https://wallet.example:3415',
        'public_key': null,
        'domain': null,
        'port': null,
      });
      expect(http.kind, EpicAddressKind.http);
      expect(http.publicKey, isNull);
      expect(http.domain, isNull);
      expect(http.port, isNull);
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
        EpicListenerInfo.fromJson({
          'listener_id': 3,
          'handle': 7,
          'address': 'key@box.example',
        }),
        const EpicListenerInfo(
          id: 3,
          walletHandle: 7,
          address: 'key@box.example',
        ),
      );
      expect(
        EpicListenerInfo.fromJson({
          'listener_id': null,
          'handle': null,
          'address': null,
        }),
        isNull,
      );
      expect(
        () => EpicListenerInfo.fromJson({
          'listener_id': 3,
          'handle': null,
          'address': 'key@box.example',
        }),
        throwsFormatException,
      );
      expect(
        () => EpicListenerInfo.fromJson({'listener_id': 3, 'handle': 7}),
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
        'error': 'the Epicbox server closed the connection',
      });
      expect(failed.error, contains('closed the connection'));
      expect(failed, isNot(stop));
      expect(
        () => EpicListenerStop.fromJson({'error': null}),
        throwsFormatException,
      );
    });
  });
}
