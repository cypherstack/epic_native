# epic_native_example

A small app that exercises epic_native through the real native library. On start it opens the Floonet wallet `example` (or creates it with a freshly generated 24-word mnemonic), then shows the first three words of the phrase and the Epicbox address. The "Balance (local)" button reads the balance from local state only. The node URL points at a port where nothing listens, and the app does not need one.

Run it with `flutter run -d linux`. The integration test is `xvfb-run -a flutter test integration_test -d linux` when there is no display. The first build compiles the Rust library through the build hook of package:epic_native, which takes a few minutes. The wallet is stored under the application support directory, in `epic/example`.

The app depends on `epic_native` only. `lib/src/wallet_paths.dart` (`WalletPaths`, the wallet directory under the application support directory) is example code to copy into an app. Its tests are in `test/helpers_test.dart`. This app is the Flutter bundling gate of `tool/ci.dart` (`flutter-analyze`, `flutter-test`, `flutter-build`).
