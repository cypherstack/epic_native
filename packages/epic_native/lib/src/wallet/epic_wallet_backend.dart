import '../errors/epic_exception.dart';
import '../models/epic_address_validation.dart';
import '../models/epic_listener.dart';
import '../models/epic_mnemonic_validation.dart';
import '../models/epic_network.dart';
import '../models/epic_node_info.dart';
import '../models/epic_slatepack.dart';
import '../models/epic_wallet_config.dart';
import 'epic_wallet_api.dart';

/// The operations of a EPIC backend that need no open wallet, and the way
/// to get one: [create] and [open].
///
/// A backend package provides the implementation, such as
/// epic_native's `EpicNativeBackend`. App code that takes a
/// [EpicWalletBackend] instead of calling the backend's classes directly can
/// be tested with a fake.
abstract interface class EpicWalletBackend {
  /// Generates a new BIP39 mnemonic of [wordCount] words (12, 15, 18, 21 or
  /// 24).
  ///
  /// Throws [EpicInvalidArgumentException] for any other count, and
  /// [ArgumentError] for a count that is not between 0 and 4294967295.
  Future<String> generateMnemonic({int wordCount = 24});

  /// Checks a mnemonic. A bad phrase is a result with `valid` false, not an
  /// error.
  Future<EpicMnemonicValidation> validateMnemonic(String mnemonic);

  /// Checks [address] for [network].
  ///
  /// Accepts an Epicbox address (a public key, with or without `epicbox://`
  /// and with or without `@` and a relay) and an `http(s)` URL. Throws
  /// [EpicInvalidAddressException] for anything else, including an Epicbox
  /// address of the other network.
  Future<EpicAddressValidation> validateAddress(
    String address,
    EpicNetwork network,
  );

  /// [validateAddress] without a future.
  ///
  /// The check is stateless and fast, so it can back a synchronous
  /// validator such as Stack Wallet's
  /// `CryptoCurrency.validateAddress`. Same results and exceptions as
  /// [validateAddress].
  ///
  /// A backend that cannot answer without waiting (one that asks a remote
  /// service, say) throws [EpicNotSupportedException] here and leaves the
  /// work to [validateAddress].
  EpicAddressValidation validateAddressSync(String address, EpicNetwork network);

  /// Asks a node for its version and chain tip without a wallet.
  ///
  /// It is stateless, so no wallet's [EpicWalletConfig.networkEnabled]
  /// applies to it. [network] is the network the caller works with; the
  /// node is not checked against it.
  ///
  /// Throws [EpicNodeException] when it cannot be reached and
  /// [EpicInvalidArgumentException] for a bad URL.
  Future<EpicNodeInfo> testNodeConnection({
    required String nodeUrl,
    String? apiSecret,
    required EpicNetwork network,
  });

  /// Creates a wallet in `<config.walletDir>/wallet_data` and opens it.
  ///
  /// With a null [mnemonic] a new 24-word seed is generated; otherwise the
  /// 12 to 24 word phrase is used. Nothing contacts the node, and nothing
  /// is scanned: a restored wallet finds its funds with
  /// [EpicWalletApi.scan].
  ///
  /// Throws [EpicWalletExistsException] if the directory already holds a
  /// wallet, [EpicInvalidMnemonicException] for a bad phrase and
  /// [EpicInvalidArgumentException] for a bad configuration.
  ///
  /// Throws [EpicWalletBusyException] when another wallet in this process
  /// holds the directory, or one that was closed is still finishing a call.
  /// The error is reported as it is and never retried. Close the other
  /// wallet, reuse it, or let the caller decide whether to wait.
  Future<EpicWalletApi> create({
    required EpicWalletConfig config,
    String? mnemonic,
    required String password,
  });

  /// Opens the wallet in `<config.walletDir>/wallet_data`. Nothing contacts
  /// the node.
  ///
  /// Throws [EpicWalletNotFoundException] if there is no wallet and
  /// [EpicInvalidPasswordException] for a wrong password.
  ///
  /// A directory can be held by one wallet per process. Throws
  /// [EpicWalletBusyException] (with `walletDir`) if it is open already, or
  /// if a wallet that was closed has a call or an Epicbox listener that has
  /// not ended yet. The error is reported as it is and never retried.
  Future<EpicWalletApi> open({
    required EpicWalletConfig config,
    required String password,
  });

  /// Deletes `<walletDir>/wallet_data` and everything in it. `walletDir`
  /// itself stays. A directory without a wallet counts as already deleted.
  ///
  /// This cannot delete a wallet that a client has open: close the client
  /// first. Throws [EpicWalletBusyException] if an open wallet in this
  /// process, or a closed one with a call still running, holds the
  /// directory. Nothing is deleted then, and the error is never retried.
  Future<void> delete({required String walletDir});

  /// Encodes slate JSON as a plain Slatepack for [network] without a
  /// wallet. Encrypting one takes a wallet: [EpicWalletApi.encodeSlatepack].
  Future<EpicSlatepack> encodeSlatepackWithoutWallet(
    String slateJson,
    EpicNetwork network,
  );

  /// Reads a plain Slatepack for [network] without a wallet.
  ///
  /// An encrypted Slatepack throws [EpicSlateException], because only a
  /// wallet can decrypt it.
  Future<EpicSlatepackInfo> decodeSlatepackWithoutWallet(
    String armored,
    EpicNetwork network,
  );

  /// The Epicbox listener registered in this process, or null.
  ///
  /// It can be one this isolate did not start, left over from before a hot
  /// restart, and it can be one that has ended and was not stopped yet.
  EpicListenerInfo? currentListener();

  /// What the listener with this id is doing. An id that names no listener
  /// reads as [EpicListenerStatus.exited].
  EpicListenerStatus listenerStatus(int listenerId);

  /// Stops the listener with this id and waits up to ten seconds for it to
  /// end. An id that names no listener counts as stopped.
  ///
  /// When the result's `stopped` is false the listener is still ending and
  /// stays registered; call this again to wait again.
  Future<EpicListenerStop> stopListener(int listenerId);
}
