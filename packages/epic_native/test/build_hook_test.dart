import 'dart:convert';
import 'dart:io';
import 'dart:isolate';

import 'package:code_assets/code_assets.dart';
import 'package:dnix/dnix.dart';
import 'package:hooks/hooks.dart';
import 'package:native_toolchain_rust/native_toolchain_rust.dart' as rust;
import 'package:test/test.dart';

import '../hook/build.dart' as hook;

void main() {
  PackageUserDefines defines(Map<String, Object?> values) => PackageUserDefines(
    workspacePubspec: PackageUserDefinesSource(
      defines: values,
      basePath: Uri.directory('/'),
    ),
  );

  BuildInput linuxInput(Directory root, {PackageUserDefines? userDefines}) {
    final input = BuildInputBuilder()
      ..setupShared(
        packageRoot: root.uri,
        packageName: 'epic_native',
        userDefines: userDefines,
        outputFile: root.uri.resolve('output.json'),
        outputDirectoryShared: root.uri.resolve('shared/'),
      )
      ..config.setupBuild(linkingEnabled: false)
      ..addExtension(
        CodeAssetExtension(
          targetOS: OS.linux,
          targetArchitecture: Architecture.x64,
          linkModePreference: LinkModePreference.dynamic,
        ),
      );
    return input.build();
  }

  test('Cargo releases exclude test-utils unless explicitly enabled', () {
    rust.RustBuilder? builder(Map<String, Object?> values) => hook.cargoBuilder(
      linuxInput(Directory.current, userDefines: defines(values)),
    );

    for (final mode in ['prebuilt', 'source', 'dev']) {
      expect(builder({'build': mode}), isNull);
    }
    final release = builder({'build': 'cargo'})!;
    expect(release.buildMode, rust.BuildMode.release);
    expect(release.features, isEmpty);
    expect(release.assetName, 'src/ffi/bindings.g.dart');
    expect(release.cratePath, 'rust');
    expect(builder({'test_utils': true})!.features, ['test-utils']);
  });

  test('an Android Cargo build names the NDK for CMake', () {
    // RandomX and ProgPoW build with CMake, which finds the NDK through
    // ANDROID_NDK_ROOT and fails without it.
    final ndk = Uri.directory('/sdk/ndk/28.2.13676358');
    final bin = ndk.resolve('toolchains/llvm/prebuilt/linux-x86_64/bin/');
    for (final (arch, triple, wrapper) in [
      (Architecture.arm64, 'aarch64_linux_android', 'aarch64-linux-android'),
      (Architecture.arm, 'armv7_linux_androideabi', 'armv7a-linux-androideabi'),
      (Architecture.x64, 'x86_64_linux_android', 'x86_64-linux-android'),
    ]) {
      final root = Directory.current.uri;
      final input = BuildInputBuilder()
        ..setupShared(
          packageRoot: root,
          packageName: 'epic_native',
          userDefines: defines({'build': 'cargo'}),
          outputFile: root.resolve('output.json'),
          outputDirectoryShared: root.resolve('shared/'),
        )
        ..config.setupBuild(linkingEnabled: false)
        ..addExtension(
          CodeAssetExtension(
            targetOS: OS.android,
            targetArchitecture: arch,
            android: AndroidCodeConfig(targetNdkApi: 24),
            cCompiler: CCompilerConfig(
              archiver: bin.resolve('llvm-ar'),
              compiler: bin.resolve('clang'),
              linker: bin.resolve('ld.lld'),
            ),
            linkModePreference: LinkModePreference.dynamic,
          ),
        );
      final environment = hook
          .cargoBuilder(input.build())!
          // The builder shows what it gives Cargo only through this field.
          // ignore: experimental_member_use
          .extraCargoEnvironmentVariables;
      expect(environment['ANDROID_NDK_ROOT'], ndk.toFilePath());
      // The NDK's compiler wrappers are .cmd files on Windows.
      final suffix = Platform.isWindows ? '.cmd' : '';
      expect(
        environment['CC_$triple'],
        bin.resolve('${wrapper}24-clang$suffix').toFilePath(),
      );
      expect(environment['CXXSTDLIB_$triple'], 'static:-bundle=c++');
      // This NDK does not exist, so there is no runtime to link.
      expect(environment, isNot(contains('CARGO_ENCODED_RUSTFLAGS')));
    }
  });

  test("an Android Cargo build links the NDK's compiler runtime", () {
    // RandomX calls __clear_cache on arm64. Without the runtime Android
    // does not load the library.
    final ndk = Directory.systemTemp.createTempSync('epic ndk_');
    addTearDown(() => ndk.deleteSync(recursive: true));
    final prebuilt = ndk.uri.resolve('toolchains/llvm/prebuilt/linux-x86_64/');
    final bin = prebuilt.resolve('bin/');
    final runtimes = Directory.fromUri(
      prebuilt.resolve('lib/clang/19/lib/linux/'),
    )..createSync(recursive: true);
    for (final (arch, target, runtime, pageSize) in [
      (Architecture.arm64, 'aarch64-linux-android', 'aarch64', true),
      (Architecture.arm, 'armv7-linux-androideabi', 'arm', false),
      (Architecture.x64, 'x86_64-linux-android', 'x86_64', true),
    ]) {
      final archive = File.fromUri(
        runtimes.uri.resolve('libclang_rt.builtins-$runtime-android.a'),
      )..createSync();
      final root = Directory.current.uri;
      final input = BuildInputBuilder()
        ..setupShared(
          packageRoot: root,
          packageName: 'epic_native',
          userDefines: defines({'build': 'cargo'}),
          outputFile: root.resolve('output.json'),
          outputDirectoryShared: root.resolve('shared/'),
        )
        ..config.setupBuild(linkingEnabled: false)
        ..addExtension(
          CodeAssetExtension(
            targetOS: OS.android,
            targetArchitecture: arch,
            android: AndroidCodeConfig(targetNdkApi: 24),
            cCompiler: CCompilerConfig(
              archiver: bin.resolve('llvm-ar'),
              compiler: bin.resolve('clang'),
              linker: bin.resolve('ld.lld'),
            ),
            linkModePreference: LinkModePreference.dynamic,
          ),
        );
      final environment = hook
          .cargoBuilder(input.build())!
          // ignore: experimental_member_use
          .extraCargoEnvironmentVariables;
      // One flag per separator, so a path with a space stays whole. The
      // page size is the flag the builder sets itself when it is given no
      // rustflags.
      expect(environment['CARGO_ENCODED_RUSTFLAGS']!.split('\x1f'), [
        if (pageSize) ...['-C', 'link-arg=-Wl,-z,max-page-size=16384'],
        '-C',
        'link-arg=${archive.path}',
      ], reason: target);
    }
  });

  test('Cargo tracks src as a directory and each source file once', () {
    final crate = Directory.systemTemp.createTempSync('epic_cargo_');
    addTearDown(() => crate.deleteSync(recursive: true));
    final src = Directory.fromUri(crate.uri.resolve('src/'))..createSync();
    final lib = File.fromUri(src.uri.resolve('lib.rs'))..createSync();
    final lock = File.fromUri(crate.uri.resolve('Cargo.lock'))..createSync();
    File.fromUri(crate.uri.resolve('target/output'))
        .createSync(recursive: true);

    final inputs = hook.cargoDependencies(crate.uri, [
      crate.uri.resolve('src'),
      lib.uri,
    ]);
    expect(inputs, unorderedEquals([src.uri, lib.uri, lock.uri]));
  });

  test('the default hook bundles the library from the dnix release', () async {
    // Serve a tiny release locally so this exercises the full hook without
    // requiring Nix, an actual release or a particular host architecture.
    final root = await Directory.systemTemp.createTemp('epic_hook_');
    addTearDown(() => root.delete(recursive: true));
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final library = await Isolate.resolvePackageUri(
      Uri.parse('package:epic_native/epic_native.dart'),
    );
    final configFile = File.fromUri(library!.resolve('../dnix.json'));
    final config =
        jsonDecode(configFile.readAsStringSync()) as Map<String, Object?>;
    config['repository'] = 'http://127.0.0.1:${server.port}/epic_native';
    File.fromUri(root.uri.resolve('dnix.json'))
        .writeAsStringSync(jsonEncode(config));
    final lock = DnixLock.write(root.uri, {
      // SHA-256 of "abc".
      'x86_64-unknown-linux-gnu/libepic_ffi.so':
          'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
    });
    final request = server.first.then((request) async {
      request.response.write('abc');
      await request.response.close();
      return request.uri.path;
    });

    final input = linuxInput(root);
    final file = File.fromUri(root.uri.resolve('input.json'));
    file.writeAsStringSync(jsonEncode(input.json));
    await hook.main(['--config', file.path]);

    expect(
      await request,
      '/epic_native/releases/download/${lock.tag}/'
      'x86_64-unknown-linux-gnu-libepic_ffi.so',
    );
    final json = File.fromUri(input.outputFile).readAsStringSync();
    final output = BuildOutput(jsonDecode(json) as Map<String, Object?>);
    final asset = output.assets.code.single;
    expect(asset.id, 'package:epic_native/src/ffi/bindings.g.dart');
    expect(asset.linkMode, isA<DynamicLoadingBundled>());
    expect(File.fromUri(asset.file!).readAsStringSync(), 'abc');
  });

  test('no code assets requested skips the build', () async {
    await testBuildHook(
      mainMethod: hook.main,
      extensions: const [],
      check: (_, output) {
        expect(output.assets.encodedAssets, isEmpty);
        expect(output.dependencies, isEmpty);
      },
    );
  });

  test('enabled: false skips dnix, Cargo and test builds', () async {
    for (final values in [
      {'enabled': false},
      {'enabled': false, 'build': 'cargo'},
      {'enabled': 'false', 'test_utils': true},
    ]) {
      await testCodeBuildHook(
        mainMethod: hook.main,
        userDefines: defines(values),
        check: (input, output) {
          expect(output.assets.code, isEmpty);
          expect(output.dependencies, isEmpty);
        },
      );
    }
  });

  for (final key in ['enabled', 'test_utils']) {
    test('$key must be a bool', () async {
      await expectLater(
        testCodeBuildHook(
          mainMethod: hook.main,
          userDefines: defines({key: 'no'}),
          check: (_, _) {},
        ),
        throwsA(isA<ArgumentError>()),
      );
    });
  }
}
