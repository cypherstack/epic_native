import 'dart:convert';
import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:dnix/dnix.dart' show buildNativeLibrary;
import 'package:hooks/hooks.dart';
import 'package:native_toolchain_rust/native_toolchain_rust.dart';

/// Use dnix by default. Local Cargo builds can also enable the test chain.
Future<void> main(List<String> args) async {
  // dnix owns the entire hook, so select the builder before calling build().
  final input = _readInput(args);
  final defines = input.userDefines;
  if (!input.config.buildCodeAssets ||
      !_boolUserDefine('enabled', defines['enabled'], absent: true)) {
    return build(args, (_, _) async {});
  }
  final cargo = cargoBuilder(input);
  if (cargo == null) return buildNativeLibrary(args);
  return build(args, (input, output) async {
    // Normalize Cargo's dependency paths before handing them to Dart.
    final result = BuildOutputBuilder();
    await cargo.run(input: input, output: result);
    final built = result.build();
    output.assets.code.addAll(built.assets.code);
    output.dependencies.addAll(
      cargoDependencies(input.packageRoot.resolve('rust/'), built.dependencies),
    );
  });
}

BuildInput _readInput(List<String> args) {
  for (var i = 0; i < args.length; i++) {
    final arg = args[i];
    final path = switch (arg) {
      '--config' when i + 1 < args.length => args[i + 1],
      _ when arg.startsWith('--config=') => arg.substring('--config='.length),
      _ => null,
    };
    if (path != null) {
      final json = jsonDecode(File(path).readAsStringSync());
      return BuildInput(json as Map<String, Object?>);
    }
  }
  throw ArgumentError('epic_native: missing --config.');
}

/// Configures the local release build or returns null for dnix modes.
RustBuilder? cargoBuilder(BuildInput input) {
  final defines = input.userDefines;
  final testUtils = _boolUserDefine('test_utils', defines['test_utils']);
  if (!testUtils && defines['build'] != 'cargo') return null;

  final config = input.config.code;
  final target = _rustTarget(config);
  final variable = target.replaceAll('-', '_');
  final linker = 'CARGO_TARGET_${variable.toUpperCase()}_LINKER';
  final environment = <String, String>{
    // Cargo reads this variable for git dependencies. rust/.cargo/config.toml
    // sets the same thing, but cargo looks for config files from its working
    // directory and the hook runs from elsewhere, so it is not seen. The
    // hooks runner filters the environment, so no ssh agent (SSH_AUTH_SOCK)
    // is reachable from here. The forks need none: they are public, under
    // github.com/cypherstack, and are fetched over HTTPS.
    'CARGO_NET_GIT_FETCH_WITH_CLI': 'true',
    // A build has nobody to answer a prompt, and the hook's output is
    // captured, so a question from git or ssh (a username, a key
    // passphrase, an unknown host key) would look like a build that hangs.
    // Make both fail instead. ssh asks through an askpass program when it
    // is forced to, and this one answers nothing; ssh older than 8.4
    // ignores the variable and behaves as before. The user's own ssh
    // command and configuration are left alone.
    'GIT_TERMINAL_PROMPT': '0',
    'SSH_ASKPASS_REQUIRE': 'force',
    'SSH_ASKPASS': 'false',
    // Inside an Xcode build, PATH starts with Xcode's SwiftBuild and Metal
    // toolchain directories. Under that PATH, with the crate's
    // `strip = "debuginfo"`, the host proc-macro dylibs rustc strips no
    // longer load (arc-swap fails with "can't find crate for rustversion";
    // reproduced on macOS 26 with Xcode 27 by setting that PATH alone, and
    // gone with strip = none). Xcode strips the final product itself, so
    // keep debuginfo on Apple.
    if (config.targetOS == OS.macOS || config.targetOS == OS.iOS)
      'CARGO_PROFILE_RELEASE_STRIP': 'none',
    // The deployment floors. Without them rustc links for iOS 10 while
    // Xcode's clang compiles the C and C++ code (secp256k1-zkp, RandomX,
    // ProgPoW, lmdb) for the SDK's own version, and the iOS 10 runtime
    // lacks ___chkstk_darwin.
    if (config.targetOS == OS.macOS)
      'MACOSX_DEPLOYMENT_TARGET': '${config.macOS.targetVersion}.0',
    if (config.targetOS == OS.iOS)
      'IPHONEOS_DEPLOYMENT_TARGET': '${config.iOS.targetVersion}.0',
    // Link the C++ runtime statically on Android, as flutter_libepiccash does,
    // so the library needs no libc++_shared.so beside it.
    if (config.targetOS == OS.android)
      'CXXSTDLIB_$variable': 'static:-bundle=c++',
  };
  final compiler = config.cCompiler;
  if (config.targetOS == OS.android && compiler != null) {
    // RustBuilder links with the NDK's newest API clang; link for the app's
    // minSdk instead, so no symbol newer than the floor is pulled in.
    final ndkTarget = target.replaceFirst('armv7-', 'armv7a-');
    final api = config.android.targetNdkApi;
    final suffix = Platform.isWindows ? '.cmd' : '';
    final cc = compiler.compiler
        .resolve('$ndkTarget$api-clang$suffix')
        .toFilePath();
    environment.addAll({
      'CC_$variable': cc,
      'CXX_$variable': compiler.compiler
          .resolve('$ndkTarget$api-clang++$suffix')
          .toFilePath(),
      linker: cc,
      // RandomX and ProgPoW are built by CMake, which looks for the NDK
      // here. The compiler is in <ndk>/toolchains/llvm/prebuilt/<host>/bin.
      'ANDROID_NDK_ROOT': compiler.compiler
          .resolve('../../../../../')
          .toFilePath(),
    });
    // RandomX's JIT for arm64 calls __clear_cache, which is in the NDK's
    // compiler runtime and not in Rust's. rustc links with -nodefaultlibs,
    // so clang leaves that runtime out, and Android then refuses to load
    // the library: "cannot locate symbol __clear_cache". The libraries
    // that cargo-ndk and dnix build have no such reference left open.
    final runtime = _androidCompilerRuntime(compiler.compiler, target);
    if (runtime != null) {
      environment['CARGO_ENCODED_RUSTFLAGS'] = [
        // RustBuilder sets this for the 64-bit targets unless rustflags
        // are given, as they are here.
        if (target != 'armv7-linux-androideabi') ...[
          '-C',
          'link-arg=-Wl,-z,max-page-size=16384',
        ],
        '-C',
        'link-arg=$runtime',
      ].join('\x1f');
    }
  } else if (config.targetOS == OS.linux && compiler != null) {
    environment.addAll({
      'CC_$variable': compiler.compiler.toFilePath(),
      'AR_$variable': compiler.archiver.toFilePath(),
      linker: compiler.compiler.toFilePath(),
    });
  }

  return RustBuilder(
    assetName: 'src/ffi/bindings.g.dart',
    cratePath: 'rust',
    features: [if (testUtils) 'test-utils'],
    extraCargoBuildArgs: const ['--locked', '--lib'],
    extraCargoEnvironmentVariables: environment,
  );
}

/// The NDK's compiler runtime archive for [target], next to [clang] where
/// the NDK keeps it, or null when it is not there.
String? _androidCompilerRuntime(Uri clang, String target) {
  final arch = switch (target) {
    'aarch64-linux-android' => 'aarch64',
    'armv7-linux-androideabi' => 'arm',
    _ => 'x86_64',
  };
  final versions = Directory.fromUri(clang.resolve('../lib/clang/'));
  if (!versions.existsSync()) return null;
  for (final version in versions.listSync().whereType<Directory>()) {
    final archive = File.fromUri(
      version.uri.resolve('lib/linux/libclang_rt.builtins-$arch-android.a'),
    );
    if (archive.existsSync()) return archive.path;
  }
  return null;
}

/// The cargo target triple for the asset being built.
String _rustTarget(CodeConfig config) =>
    switch ((config.targetOS, config.targetArchitecture)) {
      (OS.android, Architecture.arm) => 'armv7-linux-androideabi',
      (OS.android, Architecture.arm64) => 'aarch64-linux-android',
      (OS.android, Architecture.x64) => 'x86_64-linux-android',
      (OS.iOS, Architecture.arm64)
          when config.iOS.targetSdk == IOSSdk.iPhoneSimulator =>
        'aarch64-apple-ios-sim',
      (OS.iOS, Architecture.arm64) => 'aarch64-apple-ios',
      (OS.iOS, Architecture.x64) => 'x86_64-apple-ios',
      (OS.macOS, Architecture.arm64) => 'aarch64-apple-darwin',
      (OS.macOS, Architecture.x64) => 'x86_64-apple-darwin',
      (OS.linux, Architecture.arm64) => 'aarch64-unknown-linux-gnu',
      (OS.linux, Architecture.x64) => 'x86_64-unknown-linux-gnu',
      (OS.windows, Architecture.x64) => 'x86_64-pc-windows-msvc',
      (OS.windows, Architecture.arm64) => 'aarch64-pc-windows-msvc',
      _ => throw UnsupportedError(
        'epic_native: unsupported target '
        '${config.targetOS}/${config.targetArchitecture}',
      ),
    };

/// A boolean user-define: absent means [absent]; YAML booleans and the
/// strings `true` and `false` are accepted.
bool _boolUserDefine(String key, Object? value, {bool absent = false}) =>
    switch (value) {
      null => absent,
      false || 'false' => false,
      true || 'true' => true,
      _ => throw ArgumentError(
        'epic_native: user-define "$key" must be true or false, not "$value".',
      ),
    };

/// Merge Cargo's dep-info with the manifest, lock file and crate sources.
Set<Uri> cargoDependencies(Uri workspace, Iterable<Uri> dependencies) {
  final inputs = <Uri>{};
  for (final dependency in dependencies) {
    // Cargo lists the src directory without a trailing slash. Dart treats
    // that as a missing file and reruns the hook on every build.
    final directory = Directory.fromUri(dependency);
    inputs.add(directory.existsSync() ? directory.uri : dependency);
  }
  final crate = Directory.fromUri(workspace);
  if (!crate.existsSync()) return inputs;
  final target = crate.uri.resolve('target/').toFilePath();
  for (final entity in crate.listSync(recursive: true, followLinks: false)) {
    if (entity is! File) continue;
    if (entity.path.startsWith(target)) continue;
    inputs.add(entity.uri);
  }
  return inputs;
}
