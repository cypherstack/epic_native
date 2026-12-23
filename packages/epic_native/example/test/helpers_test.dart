import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:epic_native_example/src/wallet_paths.dart';
import 'package:path/path.dart' as p;
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:plugin_platform_interface/plugin_platform_interface.dart';

class _FakePathProvider extends PathProviderPlatform
    with MockPlatformInterfaceMixin {
  _FakePathProvider(this.support);

  final String support;

  @override
  Future<String?> getApplicationSupportPath() async => support;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('WalletPaths.defaultWalletDirectory', () {
    late Directory tmp;
    late PathProviderPlatform previous;

    setUp(() {
      previous = PathProviderPlatform.instance;
      tmp = Directory.systemTemp.createTempSync(
        'epic_example_test',
      );
      PathProviderPlatform.instance = _FakePathProvider(tmp.path);
    });

    tearDown(() {
      PathProviderPlatform.instance = previous;
      tmp.deleteSync(recursive: true);
    });

    test('returns <support>/epic/<id> and creates it', () async {
      final dir = await WalletPaths.defaultWalletDirectory('abc123');
      expect(dir, p.join(tmp.path, 'epic', 'abc123'));
      expect(Directory(dir).existsSync(), isTrue);
      expect(await WalletPaths.defaultWalletDirectory('abc123'), dir);
      expect((await WalletPaths.walletsRoot()).path, p.join(tmp.path, 'epic'));
    });

    test('rejects bad ids', () async {
      for (final id in ['', '.', '..', 'a/b', r'a\b', '../x', 'a..b']) {
        await expectLater(
          WalletPaths.defaultWalletDirectory(id),
          throwsArgumentError,
          reason: 'id "$id"',
        );
      }
      expect(Directory(p.join(tmp.path, 'epic')).existsSync(), isFalse);
    });
  });
}
