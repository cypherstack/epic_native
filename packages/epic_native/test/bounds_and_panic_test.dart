import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:test/test.dart';

import 'support.dart';

void main() {
  group('panic', () {
    test('a native panic comes back as EpicInternalPanicException', () {
      expect(
        EpicTestChain.testPanic,
        throwsA(
          isA<EpicInternalPanicException>()
              .having((e) => e.code, 'code', 16)
              .having((e) => e.message, 'message', contains('epic_test_panic')),
        ),
      );
    });

    test('the library still works after a panic', () async {
      expect(EpicTestChain.testPanic, throwsA(isA<EpicException>()));
      final mnemonic = await EpicWalletClient.generateMnemonic(wordCount: 12);
      expect(mnemonic.split(' '), hasLength(12));
    });
  });

  group('bounds', () {
    test('an empty walletDir is an invalid argument', () {
      expect(
        EpicWalletClient.create(
          config: const EpicWalletConfig(
            walletDir: '',
            network: EpicNetwork.automatedTesting,
            nodeUrl: 'http://127.0.0.1:1',
          ),
          password: 'pw',
        ),
        throwsA(isA<EpicInvalidArgumentException>()),
      );
    });

    test('an unsupported node URL is an invalid argument', () async {
      final dir = await makeTempDir();
      final config = EpicWalletConfig(
        walletDir: dir.path,
        network: EpicNetwork.automatedTesting,
        nodeUrl: 'ftp://example.com',
      );
      expect(
        EpicWalletClient.create(config: config, password: 'pw'),
        throwsA(isA<EpicInvalidArgumentException>()),
      );
    });

    test('initLogs may be repeated and rejects an unknown level', () {
      EpicWalletClient.initLogs();
      EpicWalletClient.initLogs(level: 'warn');
      EpicWalletClient.initLogs(level: 'ERROR');
      expect(
        () => EpicWalletClient.initLogs(level: 'loud'),
        throwsA(isA<EpicInvalidArgumentException>()),
      );
    });

    test(
      'a closed client throws StateError and never reaches the handle',
      () async {
        final dir = await makeTempDir();
        final wallet = await createTestWallet(dir);
        await wallet.close();
        expect(wallet.isClosed, isTrue);
        expect(wallet.getAddress, throwsStateError);
        expect(wallet.getChainHeight, throwsStateError);
        expect(wallet.getBalance, throwsStateError);
        expect(
          () => wallet.scan(startHeight: 1, blockCount: 10),
          throwsStateError,
        );
        expect(() => wallet.getMnemonic('pw'), throwsStateError);
        expect(() => wallet.changePassword('pw', 'x'), throwsStateError);
        expect(
          () => wallet.updateNetwork(
            nodeUrl: 'http://127.0.0.1:2',
            apiSecret: null,
            networkEnabled: true,
          ),
          throwsStateError,
        );
        expect(() => wallet.estimateFee(amount: BigInt.one), throwsStateError);
        expect(wallet.getTransactions, throwsStateError);
        expect(
          () => wallet.initSend(EpicSendArgs(amount: BigInt.one)),
          throwsStateError,
        );
        expect(
          () => wallet.send(
            EpicSendArgs(amount: BigInt.one),
            address: 'http://127.0.0.1:1',
          ),
          throwsStateError,
        );
        expect(() => wallet.receive('{}'), throwsStateError);
        expect(() => wallet.finalize('{}'), throwsStateError);
        expect(() => wallet.cancelTransaction(txId: 0), throwsStateError);
        expect(() => wallet.encodeSlatepack('{}'), throwsStateError);
        expect(() => wallet.decodeSlatepack('x'), throwsStateError);
        expect(wallet.startListener, throwsStateError);
      },
    );

    test('a bad handle is reported by the native library', () {
      // Bypasses the client on purpose: handle 1 << 40 was never issued.
      final ghost = EpicWalletClient.fromHandle(
        handle: 1 << 40,
        walletDir: '/nonexistent',
        network: EpicNetwork.mainnet,
      );
      expect(ghost.getAddress(), throwsA(isA<EpicInvalidHandleException>()));
      expect(ghost.startListener(), throwsA(isA<EpicInvalidHandleException>()));
      // The finalizer ignores unknown handles, so there is nothing to undo.
    });
  });

  group('EpicException.fromJson', () {
    test('InsufficientFunds exposes BigInt amounts', () {
      final e = EpicException.fromJson(
        10,
        '{"code":10,"message":"not enough","details":{"required":5000000000,"available":1234}}',
      );
      expect(e, isA<EpicInsufficientFundsException>());
      e as EpicInsufficientFundsException;
      expect(e.required, BigInt.from(5000000000));
      expect(e.available, BigInt.from(1234));
      expect(e.code, 10);
      expect(e.message, 'not enough');
    });

    test('InsufficientFunds without details has null amounts', () {
      final e = EpicException.fromJson(
        10,
        '{"code":10,"message":"m","details":null}',
      ) as EpicInsufficientFundsException;
      expect(e.required, isNull);
      expect(e.available, isNull);
    });

    test('InsufficientFunds reads integer strings', () {
      final e = EpicException.fromJson(
        10,
        '{"code":10,"message":"m","details":'
        '{"required":"18446744073709551615","available":"7"}}',
      ) as EpicInsufficientFundsException;
      expect(e.required, BigInt.parse('18446744073709551615'));
      expect(e.available, BigInt.from(7));
    });

    test('InsufficientFunds with malformed amounts gives null', () {
      for (final bad in ['"abc"', '1.5', '-1', '"-5"', 'true', '[1]', '{}']) {
        final e = EpicException.fromJson(
          10,
          '{"code":10,"message":"m","details":'
          '{"required":$bad,"available":$bad}}',
        ) as EpicInsufficientFundsException;
        expect(() => e.required, returnsNormally, reason: bad);
        expect(e.required, isNull, reason: bad);
        expect(e.available, isNull, reason: bad);
      }
      // One malformed value does not affect the other.
      final e = EpicException.fromJson(
        10,
        '{"code":10,"message":"m","details":{"required":"x","available":3}}',
      ) as EpicInsufficientFundsException;
      expect(e.required, isNull);
      expect(e.available, BigInt.from(3));
    });

    test('WalletBusy exposes the directory', () {
      final e = EpicException.fromJson(
        18,
        '{"code":18,"message":"busy","details":{"wallet_dir":"/data/w"}}',
      ) as EpicWalletBusyException;
      expect(e.walletDir, '/data/w');
      expect(e.listenerId, isNull);
      expect(e.isScanInProgress, isFalse);
    });

    test('WalletBusy for a running scan says so', () {
      final e = EpicException.fromJson(
        18,
        '{"code":18,"message":"busy","details":{"wallet_dir":"/data/w","reason":"scan_in_progress"}}',
      ) as EpicWalletBusyException;
      expect(e.isScanInProgress, isTrue);
    });

    test('WalletBusy for a taken listener slot names the listener', () {
      final e = EpicException.fromJson(
        18,
        '{"code":18,"message":"busy","details":{"listener_id":3,"handle":9}}',
      ) as EpicWalletBusyException;
      expect(e.listenerId, 3);
      expect(e.walletDir, isNull);
    });

    test('WalletNotFound and WalletExists expose the directory', () {
      final notFound = EpicException.fromJson(
        4,
        '{"code":4,"message":"m","details":{"wallet_dir":"a"}}',
      ) as EpicWalletNotFoundException;
      final exists = EpicException.fromJson(
        6,
        '{"code":6,"message":"m","details":{"wallet_dir":"b"}}',
      ) as EpicWalletExistsException;
      expect(notFound.walletDir, 'a');
      expect(exists.walletDir, 'b');
    });

    test('every known code maps to its own class', () {
      const names = {
        1: 'EpicInvalidArgumentException',
        2: 'EpicInvalidUtf8Exception',
        3: 'EpicJsonException',
        4: 'EpicWalletNotFoundException',
        5: 'EpicInvalidPasswordException',
        6: 'EpicWalletExistsException',
        7: 'EpicInvalidHandleException',
        8: 'EpicLifecycleException',
        9: 'EpicNodeException',
        10: 'EpicInsufficientFundsException',
        11: 'EpicSlateException',
        12: 'EpicTransactionException',
        13: 'EpicNotFoundException',
        14: 'EpicCancelledException',
        15: 'EpicIoException',
        16: 'EpicInternalPanicException',
        17: 'EpicInternalException',
        18: 'EpicWalletBusyException',
        19: 'EpicHttpException',
        20: 'EpicNotSupportedException',
        21: 'EpicInvalidAddressException',
        22: 'EpicInvalidMnemonicException',
      };
      for (final entry in names.entries) {
        final e = EpicException.fromJson(
          entry.key,
          '{"code":${entry.key},"message":"m","details":null}',
        );
        expect(e.runtimeType.toString(), entry.value, reason: '${entry.key}');
        expect(e.code, entry.key);
        expect(e.details, isNull);
      }
    });

    test('an unknown code maps to EpicUnknownException', () {
      final e = EpicException.fromJson(
        999,
        '{"code":999,"message":"from the future","details":{"x":1}}',
      );
      expect(e, isA<EpicUnknownException>());
      expect(e.code, 999);
      expect(e.message, 'from the future');
      expect(e.details, {'x': 1});
    });

    test('text that is not JSON becomes the message', () {
      final e = EpicException.fromJson(17, 'plain text');
      expect(e, isA<EpicInternalException>());
      expect(e.message, 'plain text');
      expect(e.details, isNull);
    });

    test('the sealed hierarchy can be switched over', () {
      String describe(EpicException e) => switch (e) {
        EpicWalletBusyException() => 'busy',
        EpicInvalidPasswordException() => 'password',
        _ => 'other',
      };
      expect(describe(EpicException.fromJson(18, '{}')), 'busy');
      expect(describe(EpicException.fromJson(5, '{}')), 'password');
      expect(describe(EpicException.fromJson(1, '{}')), 'other');
    });
  });
}
