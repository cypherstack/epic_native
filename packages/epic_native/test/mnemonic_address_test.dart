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
    late EpicWalletClient wallet;
    late String publicKey;

    // Every wallet of this test process is on the automated testing network,
    // because the process holds one network at a time. The wallet stays open
    // for the whole test, so the network is held while the address is checked.
    setUp(() async {
      final dir = await makeTempDir();
      wallet = await createTestWallet(dir);
      publicKey = (await wallet.getAddress()).publicKey;
    });

    test('an address is a 52 character key for an index', () async {
      expect(publicKey, hasLength(52));
      final first = await wallet.getAddress();
      expect(first, EpicAddressInfo(publicKey: publicKey, index: 0));
      final second = await wallet.getAddress(index: 1);
      expect(second.index, 1);
      expect(second.publicKey, hasLength(52));
      expect(second.publicKey, isNot(publicKey));
      expect(await wallet.getAddress(index: 1), second);
      expect(
        first.addressOn(EpicboxServer()),
        '$publicKey@epicbox.epiccash.com',
      );
    });

    test('accepts the key alone and with the scheme', () async {
      for (final form in [publicKey, ' $publicKey ', 'epicbox://$publicKey']) {
        final result = await EpicWalletClient.validateAddress(
          form,
          EpicNetwork.automatedTesting,
        );
        expect(result.kind, EpicAddressKind.epicbox, reason: form);
        // Without a server the address names epic-wallet's default one.
        expect(result.address, '$publicKey@epicbox.epiccash.com');
        expect(result.publicKey, publicKey);
        expect(result.domain, 'epicbox.epiccash.com');
        expect(result.port, isNull);
      }
    });

    test('accepts the key with a server', () async {
      final result = await EpicWalletClient.validateAddress(
        '$publicKey@box.example:8443',
        EpicNetwork.automatedTesting,
      );
      expect(result.address, '$publicKey@box.example:8443');
      expect(result.publicKey, publicKey);
      expect(result.domain, 'box.example');
      expect(result.port, 8443);
      expect(
        result.address,
        EpicboxServer(domain: 'box.example', port: 8443).addressOf(publicKey),
      );
    });

    test('validateAddressSync gives the same answer on this isolate', () async {
      final result = EpicWalletClient.validateAddressSync(
        publicKey,
        EpicNetwork.automatedTesting,
      );
      expect(
        result,
        await EpicWalletClient.validateAddress(
          publicKey,
          EpicNetwork.automatedTesting,
        ),
      );
      expect(
        () => EpicWalletClient.validateAddressSync(
          'nope',
          EpicNetwork.automatedTesting,
        ),
        throwsA(isA<EpicInvalidAddressException>()),
      );
    });

    test('an Epicbox address of another network is not checked', () {
      for (final other in [EpicNetwork.mainnet, EpicNetwork.floonet]) {
        expect(
          EpicWalletClient.validateAddress(publicKey, other),
          throwsA(isA<EpicNotSupportedException>()),
          reason: other.name,
        );
        expect(
          () => EpicWalletClient.validateAddressSync(publicKey, other),
          throwsA(isA<EpicNotSupportedException>()),
          reason: other.name,
        );
      }
    });

    test('accepts an http URL for every network', () async {
      final result = await EpicWalletClient.validateAddress(
        'https://wallet.example.com:3415/',
        EpicNetwork.mainnet,
      );
      expect(result.kind, EpicAddressKind.http);
      expect(result.address, 'https://wallet.example.com:3415');
      expect(result.publicKey, isNull);
      expect(result.domain, isNull);
      expect(result.port, isNull);

      final foreign = await EpicWalletClient.validateAddress(
        'http://10.0.0.2:3415/v2/foreign',
        EpicNetwork.floonet,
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
        '$publicKey@box.example:',
        '$publicKey@box.example:65536',
        '$publicKey@box.example:port',
      ]) {
        expect(
          EpicWalletClient.validateAddress(bad, EpicNetwork.automatedTesting),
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
