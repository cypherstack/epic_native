import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import 'support.dart';

// EpicNativeBackend only delegates to EpicWalletClient's statics; these
// tests call every method once through the EpicWalletBackend type.
void main() {
  const EpicWalletBackend backend = EpicNativeBackend();

  test('mnemonic and address checks', () async {
    final phrase = await backend.generateMnemonic(wordCount: 12);
    expect(phrase.split(' '), hasLength(12));
    final check = await backend.validateMnemonic(phrase);
    expect(check.valid, isTrue);
    expect(check.wordCount, 12);
    expect((await backend.validateMnemonic('abandon')).valid, isFalse);

    final dir = await makeTempDir();
    final wallet = await createTestWallet(dir);
    final address = await wallet.getAddress();
    final validation = await backend.validateAddress(
      address.epicboxAddress,
      EpicNetwork.automatedTesting,
    );
    expect(validation.kind, EpicAddressKind.epicbox);
    expect(validation.address, address.epicboxAddress);
    expect(validation.publicKey, address.publicKey);
    expect(
      backend.validateAddressSync(
        address.publicKey,
        EpicNetwork.automatedTesting,
      ),
      validation,
    );
  });

  test('create, open and delete', () async {
    final dir = await makeTempDir();
    final config = testConfig(dir);

    final created = await backend.create(
      config: config,
      mnemonic: knownMnemonic,
      password: 'pw',
    );
    expect(created, isA<EpicWalletClient>());
    final address = await created.getAddress();
    await created.close();

    final opened = await backend.open(config: config, password: 'pw');
    expect(await opened.getAddress(), address);
    await opened.close();

    await backend.delete(walletDir: dir.path);
    await expectLater(
      backend.open(config: config, password: 'pw'),
      throwsA(isA<EpicWalletNotFoundException>()),
    );
  });

  test('wallet-less node and Slatepack calls', () async {
    await expectLater(
      backend.testNodeConnection(
        nodeUrl: 'http://127.0.0.1:1',
        network: EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicNodeException>()),
    );
    await expectLater(
      backend.decodeSlatepackWithoutWallet(
        'not a slatepack',
        EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicSlateException>()),
    );
    await expectLater(
      backend.encodeSlatepackWithoutWallet(
        'not a slate',
        EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicException>()),
    );
  });

  test('listener calls without a listener', () async {
    // Another test file may hold the one listener of the process, so this
    // only uses an id no listener has.
    const noListener = 0x7FFFFFFFFFFFFFFF;
    expect(backend.listenerStatus(noListener), EpicListenerStatus.exited);
    final stop = await backend.stopListener(noListener);
    expect(stop.stopped, isTrue);
    expect(stop.error, isNull);
    expect(backend.currentListener, returnsNormally);
  });
}
