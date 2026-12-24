# Epic Cash for Dart

Dart and Flutter packages for [Epic Cash](https://epiccash.com) (EPIC)
wallets.

| Package | Source | |
|---|---|---|
| [epic_native](https://pub.dev/packages/epic_native) | [`packages/epic_native`](https://github.com/cypherstack/epic_native/tree/main/packages/epic_native) | A native EPIC wallet backend. A Dart build hook uses [dnix](https://github.com/cypherstack/dnix) to bundle the Rust library as a code asset. The package includes the wallet API, models and exceptions. |
| [epic](https://pub.dev/packages/epic) | [`packages/epic`](https://github.com/cypherstack/epic_dart/tree/main/packages/epic) | The same wallet API as a pure Dart package with no native code, for code and test fakes that should not depend on a backend. |

An application that uses EPIC wallets depends on `epic_native` alone.

The Rust crates come from
[cypherstack/epic-wallet](https://github.com/cypherstack/epic-wallet), with
the node crates from [EpicCash/epic](https://github.com/EpicCash/epic) and
[cypherstack/epic](https://github.com/cypherstack/epic).

## Development

The repository is a pub workspace. `dart pub get` at the root resolves both
packages, the example app and the test consumer. `dart run tool/ci.dart`
runs the checks: the Rust tests and lints, the bindings check, and both
packages' analysis and tests.

`tool/regtest.sh` starts a private chain and runs payments against the
`epic-wallet` command line wallet. With `EPIC_LEGACY_LIB` set to
flutter_libepiccash's native library it also pays in both directions between
this package and that library, as slates and over an Epicbox server, and
takes over a wallet that library used. The wallets under
`packages/epic_native/test/fixtures` were written by that
library through `tool/legacy_fixture.dart`; `test/legacy_wallet_test.dart`
opens them.

The workspace sets `test_utils: true` to build the test chain with Cargo.
For the Cargo and dnix build modes and instructions for updating release hashes,
see [the native package](https://github.com/cypherstack/epic_native/tree/main/packages/epic_native#build-options).

To check the exports of existing dnix binaries, put LLVM's `llvm-nm` and
`llvm-readobj` on `PATH` and run from the repository root.

```sh
dart tool/ci.dart --dnix-symbols
```

This checks every library listed in `dnix.lock` under
`packages/epic_native/.dart_tool/dnix/` after `update_lock.dart`. To check
a subset, pass one or more files or directories after `--dnix-symbols`.
The command runs only the export check. Each library must export 31
standard `epic_*` symbols and no `epic_test_*` symbols.

## License

MIT. See `LICENSE`.
