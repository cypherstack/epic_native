# epic_native

A [Epic Cash](https://www.epic.mw) (EPIC) wallet for Dart and Flutter. The package contains
the wallet API, its models and exceptions, and a native backend built from
the EPIC wallet Rust crates. A Dart build hook uses
[dnix](https://pub.dev/packages/dnix) to download or build the library
and bundle it as a code asset. No plugin registration is needed.

You can also [build directly with Cargo](#build-options).

The Rust crates come from
[cypherstack/epic-wallet](https://github.com/cypherstack/epic-wallet), with
EPIC core from [cypherstack/epic-node](https://github.com/cypherstack/epic-node),
at the revisions pinned in `rust/Cargo.toml`. They are the revisions
flutter_libepic used, so a wallet it wrote opens unchanged.

## Features

- Create, restore, open and delete wallets; generate and validate recovery
  phrases; change the password.
- Balances, transaction history and chain height, with scanning in ranges
  of blocks.
- Slate exchanges by hand (create, receive, finalize) with the slates
  carried as Slatepacks, optionally encrypted for the recipient, and
  decoding a Slatepack with or without a wallet.
- Sends through an Epicbox relay and direct HTTP sends, and an Epicbox
  listener that receives payments while it runs.
- Fee estimates and cancelling transactions.
- Epicbox and HTTP address validation and node connection checks.

Wallet calls are serialized per wallet and run outside the calling isolate.
Native handles are closed deterministically, with a finalizer as a fallback.

## Requirements

The default build downloads the native release on first use. dnix checks
the library's SHA-256 against `dnix.lock` before bundling it and reuses a
verified copy on later builds. This mode needs no local Rust or Nix setup.

The package supports Android API 21+ (arm, arm64, x64), iOS 13+ (14+ on
arm64 simulators), macOS 11+ and Linux with glibc 2.28+ on x64 and arm64,
and Windows on x64. These are the targets flutter_libepic had. The web is
not supported.

## Usage

```dart
import 'package:epic_native/epic_native.dart';

Future<void> main() async {
  final wallet = await EpicWalletClient.open(
    config: const EpicWalletConfig(
      walletDir: '/data/epic/main',
      network: EpicNetwork.mainnet,
      nodeUrl: 'https://node.example.com:3413',
    ),
    password: 'password',
  );
  try {
    final balance = await wallet.getBalance();
    print(formatEpic(balance.amountCurrentlySpendable));
  } finally {
    await wallet.close();
  }
}
```

`EpicWalletClient` implements `EpicWalletApi`. Code that should not depend on
the native backend can take a `EpicWalletBackend` and be given a
`EpicNativeBackend`, or a fake in tests. Amounts are exact `BigInt` base units;
`parseEpic` and `formatEpic` convert them to and from text.

The example app in `example/` opens a Floonet wallet through the native
library.

### One network and one listener per process

The EPIC crates keep the network (mainnet, Floonet or a test network) in
process-wide state. A process should open wallets of one network only.
They also allow one Epicbox listener at a time. `startListener` throws a
`EpicWalletBusyException` with the running listener's id while another
wallet's listener holds that slot, and `EpicWalletClient.currentListener`,
`listenerStatus` and `stopListener` work without the wallet that started
it. A listener keeps its wallet's directory open after `close()` until it
has ended.

## Build options

To build from source, set `build` in the application's root `pubspec.yaml`.
Use this mode when testing a commit before its native release is published.

```yaml
hooks:
  user_defines:
    epic_native:
      build: source
```

- `prebuilt` (default) downloads the release named by `dnix.lock`.
- `source` builds with Nix and checks the result against the same lock.
- `dev` builds with Nix and skips the hash and Xcode version checks while
  you edit Rust code.
- `cargo` runs a local `cargo build --release --locked --lib` using
  [rustup](https://rustup.rs), the version in `rust/rust-toolchain.toml`
  and the platform's native toolchain. It skips dnix downloads, Nix and
  `dnix.lock` verification. Pub still resolves the dnix Dart dependency.
  An Apple Silicon Mac without Rosetta also needs `protoc` on `PATH`.

To use a mirror in `prebuilt` mode, set `mirror` under `epic_native` to a
URL such as `https://mirror.example/epic_native/{tag}/{asset}`. dnix still
checks the downloaded file against `dnix.lock`.

Source and development builds need [Nix](https://nixos.org/download/) on
Linux, an Apple Silicon Mac or WSL2 on Windows. Apple targets need macOS
with Xcode (27.0 for verified builds). Android targets need an x64 Linux
host or an Apple Silicon Mac. The optional `wsl_distribution` setting
selects a WSL2 distribution.

Set `enabled: false` under `epic_native` to skip the native build entirely.
Calls into the backend then fail.

This repository's workspace sets `test_utils: true` for its in-process
test chain. This setting takes precedence over `build` and enables Cargo's
`test-utils` feature. Leave it off in applications so the library excludes
the `epic_test_*` functions.

### Maintaining the native release

Run these commands in `packages/epic_native` after `dart pub get` at the
workspace root. Use plain `dart` so the tools run without the build hook.

```sh
dart tool/update_lock.dart
dart tool/verify_release.dart android
```

The first command builds all targets on an Apple Silicon Mac with the
pinned Xcode. Stage new Rust files first so Nix can see them, then commit
`dnix.lock` with the source change. The second command checks one platform
or target triple. The native workflow runs when the Rust sources, native
configuration, package manifest or workflow change. It compares builds
across hosts and publishes the matching release on a push to `main`.
A manual run verifies the builds without publishing.

Before publishing `epic_native` to pub.dev, confirm that the
[GitHub releases](https://github.com/cypherstack/epic_native/releases)
include `native-<release>` for the `release` value in `dnix.lock`. The
default build needs those files.

When upgrading dnix, update the hosted dependency and pin its release
commit in both `flake.nix` and `.github/workflows/native.yml`. Run
`nix flake lock` in this package before rebuilding. The Rust build scripts
compile protobuf definitions; `dnix.json` adds `protoc` under `rust.tools`
and points `PROTOC` at it.

## Libraries

- `package:epic_native/epic_native.dart`: the API and the native backend.
  Applications import this one.
- `package:epic_native/epic.dart`: the API without the backend.
- `package:epic_native/testing.dart`: `EpicTestChain`, which creates wallets
  on an in-process chain and mines blocks for them. It needs `test_utils`.
- `package:epic_native/codec.dart`: the JSON decoding the backend uses.
  Applications do not need it.

## License

MIT. See `LICENSE`. The EPIC crates compiled into the library are Apache-2.0,
so an application that ships it includes their license as well.
