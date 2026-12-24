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
      address.publicKey,
      EpicNetwork.automatedTesting,
    );
    expect(validation.kind, EpicAddressKind.epicbox);
    expect(validation.address, address.addressOn(EpicboxServer()));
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

  test('a node check without a wallet', () async {
    await expectLater(
      backend.getNodeTip(
        nodeUrl: 'http://127.0.0.1:1',
        network: EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicNodeException>()),
    );
    await expectLater(
      backend.testNodeConnection(
        nodeUrl: 'http://127.0.0.1:1',
        network: EpicNetwork.automatedTesting,
      ),
      throwsA(isA<EpicNodeException>()),
    );
  });

  test('listener calls without a listener', () async {
    const noListener = 0x7FFFFFFFFFFFFFFF;
    expect(backend.listenerStatus(noListener), EpicListenerStatus.exited);
    final stop = await backend.stopListener(noListener);
    expect(stop.stopped, isTrue);
    expect(stop.error, isNull);

    final dir = await makeTempDir();
    final EpicWalletApi wallet = await createTestWallet(dir);
    expect(wallet.currentListener(), isNull);
  });
}
