/// The native EPIC wallet backend, over the epic-ffi Rust library.
///
/// The build hook bundles the Rust library through dnix. The package includes
/// the wallet API, models and exceptions, so an app depends on and imports
/// epic_native alone. Start with [EpicWalletClient], or with
/// [EpicNativeBackend] where code takes an [EpicWalletBackend].
library;

export 'epic.dart';

export 'src/wallet/epic_native_backend.dart';
export 'src/wallet/epic_wallet_client.dart';
