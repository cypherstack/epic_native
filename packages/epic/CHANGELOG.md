## 0.0.1

Initial release.

- `EpicWalletBackend` and `EpicWalletApi`, the interfaces of an EPIC wallet
  backend: wallets, balances, scanning, history, slate exchanges by hand,
  Epicbox and HTTP sends, the Epicbox listener and cancellation.
- Typed models, wallet events and a sealed `EpicException` hierarchy.
- `parseEpic` and `formatEpic` for exact `BigInt` amounts in base units.
- Pure Dart with no runtime dependencies, so it also compiles for the web.
