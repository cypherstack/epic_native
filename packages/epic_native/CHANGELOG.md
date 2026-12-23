## 0.0.1

Initial release.

- `EpicWalletClient`, a native EPIC wallet over the epic-ffi Rust library,
  and `EpicNativeBackend`, which creates, restores, opens and deletes wallets
  behind the `EpicWalletBackend` interface. The library is built from the
  epic-wallet and node revisions flutter_libepiccash used.
- The wallet API with its typed models, a sealed `EpicException` hierarchy,
  wallet events, and `parseEpic` and `formatEpic` for exact amounts in base
  units.
- Scanning in ranges of blocks, balances, history and chain height.
- Slate exchanges by hand, direct HTTP sends, Epicbox sends, an Epicbox
  listener per wallet that can be stopped, fee estimates and cancellation.
- A build hook that downloads the prebuilt Rust library with dnix and
  verifies it against `dnix.lock`, or builds it with `build: source`,
  `build: dev` or `build: cargo`. `test_utils: true` adds the in-process
  test chain, `mirror` sets another download location and `enabled: false`
  skips the build.
- `package:epic_native/testing.dart`, for tests on an in-process chain.
