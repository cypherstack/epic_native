import 'package:epic_native/epic_native.dart';
import 'package:test/test.dart';

import 'support.dart';

void main() {
  group('mnemonic', () {
    for (final count in [12, 24]) {
      test('generates $count valid words', () async {
        final mnemonic = await EpicWalletClient.generateMnemonic(
          wordCount: count,
        );
        expect(mnemonic.split(' '), hasLength(count));
        final check = await EpicWalletClient.validateMnemonic(mnemonic);
        expect(check.valid, isTrue);
        expect(check.wordCount, count);
      });
    }

    test('defaults to 24 words', () async {
      final mnemonic = await EpicWalletClient.generateMnemonic();
      expect(mnemonic.split(' '), hasLength(24));
    });

    test('rejects an unsupported word count', () {
      expect(
        EpicWalletClient.generateMnemonic(wordCount: 13),
        throwsA(isA<EpicInvalidArgumentException>()),
      );
    });

    test('validates a known phrase', () async {
      final check = await EpicWalletClient.validateMnemonic(knownMnemonic);
      expect(check, const EpicMnemonicValidation(valid: true, wordCount: 12));
    });

    test('a bad checksum is a result, not an error', () async {
      final check = await EpicWalletClient.validateMnemonic(
        List.filled(12, 'abandon').join(' '),
      );
      expect(check.valid, isFalse);
      expect(check.wordCount, 12);
    });

    test('a word outside the list is invalid', () async {
      final check = await EpicWalletClient.validateMnemonic('not a phrase');
      expect(check.valid, isFalse);
      expect(check.wordCount, 3);
    });

    test('creating a wallet from a bad phrase fails', () async {
      final dir = await makeTempDir();
      expect(
        EpicWalletClient.create(
          config: testConfig(dir),
          mnemonic: List.filled(12, 'abandon').join(' '),
          password: 'pw',
        ),
        throwsA(isA<EpicInvalidMnemonicException>()),
      );
    });
  });

  group('address', () {
    late String address;
    late String publicKey;

    setUp(() async {
      final dir = await makeTempDir();
      final wallet = await createTestWallet(dir);
      final info = await wallet.getAddress();
      address = info.epicboxAddress;
      publicKey = info.publicKey;
    });

    test('a wallet on a test network has an x address', () {
      expect(publicKey, hasLength(52));
      expect(publicKey, startsWith('x'));
      expect(address, 'epicbox://$publicKey');
    });

    test('accepts the Epicbox address on a test network', () async {
      final result = await EpicWalletClient.validateAddress(
        address,
        EpicNetwork.automatedTesting,
      );
      expect(result.kind, EpicAddressKind.epicbox);
      expect(result.address, address);
      expect(result.publicKey, publicKey);
    });

    test('validateAddressSync gives the same answer on this isolate', () {
      final result = EpicWalletClient.validateAddressSync(
        address,
        EpicNetwork.automatedTesting,
      );
      expect(result.kind, EpicAddressKind.epicbox);
      expect(result.address, address);
      expect(
        () => EpicWalletClient.validateAddressSync(address, EpicNetwork.mainnet),
        throwsA(isA<EpicInvalidAddressException>()),
      );
      expect(
        () => EpicWalletClient.validateAddressSync('nope', EpicNetwork.mainnet),
        throwsA(isA<EpicInvalidAddressException>()),
      );
    });

    test('accepts the key alone and with a relay', () async {
      final bare = await EpicWalletClient.validateAddress(
        ' $publicKey ',
        EpicNetwork.floonet,
      );
      expect(bare.address, address);

      final relayed = await EpicWalletClient.validateAddress(
        '$address@relay.example:8443',
        EpicNetwork.floonet,
      );
      expect(relayed.address, '$address@relay.example:8443');
      expect(relayed.publicKey, publicKey);

      // The default relay is not repeated.
      final standard = await EpicWalletClient.validateAddress(
        '$address@epicbox.epic.mw:443',
        EpicNetwork.floonet,
      );
      expect(standard.address, address);
    });

    test('rejects a test network address on mainnet', () {
      expect(
        EpicWalletClient.validateAddress(address, EpicNetwork.mainnet),
        throwsA(isA<EpicInvalidAddressException>()),
      );
    });

    test('rejects a mainnet address on a test network', () async {
      final dir = await makeTempDir();
      final wallet = await createTestWallet(dir, network: EpicNetwork.mainnet);
      final mainnet = await wallet.getAddress();
      expect(mainnet.publicKey, startsWith('q'));
      final ok = await EpicWalletClient.validateAddress(
        mainnet.epicboxAddress,
        EpicNetwork.mainnet,
      );
      expect(ok.kind, EpicAddressKind.epicbox);
      expect(
        EpicWalletClient.validateAddress(mainnet.epicboxAddress, EpicNetwork.floonet),
        throwsA(isA<EpicInvalidAddressException>()),
      );
    });

    test('accepts an http URL', () async {
      final result = await EpicWalletClient.validateAddress(
        'https://wallet.example.com:3415/',
        EpicNetwork.mainnet,
      );
      expect(result.kind, EpicAddressKind.http);
      expect(result.address, 'https://wallet.example.com:3415');
      expect(result.publicKey, isNull);

      final foreign = await EpicWalletClient.validateAddress(
        'http://10.0.0.2:3415/v2/foreign',
        EpicNetwork.mainnet,
      );
      expect(foreign.address, 'http://10.0.0.2:3415');
    });

    test('rejects text that is no address', () {
      for (final bad in [
        '',
        'hello',
        'epicbox://',
        'epicbox://tooshort',
        'ftp://example.com',
      ]) {
        expect(
          EpicWalletClient.validateAddress(bad, EpicNetwork.mainnet),
          throwsA(isA<EpicInvalidAddressException>()),
          reason: bad,
        );
      }
    });

    test('rejects a URL with credentials or a query', () {
      for (final bad in [
        'http://user:pw@example.com',
        'http://example.com/?a=b',
        'http://example.com/#frag',
      ]) {
        expect(
          EpicWalletClient.validateAddress(bad, EpicNetwork.mainnet),
          throwsA(isA<EpicInvalidAddressException>()),
          reason: bad,
        );
      }
    });
  });
}
