# epic

A backend-neutral Dart API for an [Epic Cash](https://epiccash.com)
(EPIC) wallet.

It includes:

- `EpicWalletBackend` for creating, restoring, opening, deleting and
  validating wallets
- `EpicWalletApi` for balances, scans, transactions, slate exchanges by
  hand, Epicbox and HTTP sends, the Epicbox listener and cancellation
- typed models, wallet events, and a sealed `EpicException` hierarchy
- `parseEpic` and `formatEpic` for exact `BigInt` amounts in base units

The package is pure Dart with no runtime dependencies, so it runs anywhere
Dart does, including the web. Use it for code that works with any wallet
backend, and for backends and test fakes that implement one.

```dart
import 'package:epic/epic.dart';

Future<String> addressFor(
  EpicWalletBackend backend,
  EpicWalletConfig config,
) async {
  final wallet = await backend.open(config: config, password: 'password');
  try {
    return (await wallet.getAddress()).addressOn(EpicboxServer());
  } finally {
    await wallet.close();
  }
}
```

## Native backend

[epic_native](https://pub.dev/packages/epic_native) implements this API over
the EPIC wallet Rust crates. It carries the same API in its own library and
does not depend on this package, so an app that uses epic_native imports
`package:epic_native/epic_native.dart` alone.

## License

MIT. See `LICENSE`.
