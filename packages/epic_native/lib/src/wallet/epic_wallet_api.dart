import '../errors/epic_exception.dart';
import '../models/epic_address_info.dart';
import '../models/epic_balance.dart';
import '../models/epic_chain_tip.dart';
import '../models/epic_fee_estimate.dart';
import '../models/epic_finalize_result.dart';
import '../models/epic_listener.dart';
import '../models/epic_network.dart';
import '../models/epic_scan_result.dart';
import '../models/epic_send_args.dart';
import '../models/epic_slate.dart';
import '../models/epic_tx_list.dart';
import '../models/epic_wallet_config.dart';
import '../models/epicbox_server.dart';
import 'epic_wallet_backend.dart';
import 'epic_wallet_event.dart';

/// One open EPIC wallet, whatever backend runs it.
///
/// Get one from an [EpicWalletBackend]: `create` or `open`.
/// epic_native's `EpicWalletClient` is the implementation over
/// the native library, and the documentation here describes its behaviour,
/// which every backend should match. Code written against this interface
/// can be tested with a hand-written fake.
///
/// It is not called `EpicWallet` because Stack Wallet's own wallet class for
/// EPIC holds one of these.
///
/// Operations of one wallet run one after another in the order they were
/// called. Amounts are `BigInt` base units; see `formatEpic` and `parseEpic`.
///
/// Errors reach the caller in three ways:
/// - A bad argument ([ArgumentError]: a negative or out of range number, an
///   amount that does not fit the native argument) and use after [close]
///   ([StateError]) are thrown synchronously, before a future exists. They
///   are programming errors, so they do not reach a `catchError` on the
///   returned future. The one bad argument found later is a string with
///   U+0000: it is rejected where it is converted, inside the operation, so
///   its [ArgumentError] arrives through the future.
/// - Everything the wallet library reports arrives as an [EpicException]
///   through the returned future.
/// - Library output that does not have the documented shape surfaces as a
///   [FormatException], also through the returned future. It means a
///   mismatch between the backend and its library, not a wallet problem.
///
/// While the network is turned off ([EpicWalletConfig.networkEnabled], or
/// [updateNetwork] with `networkEnabled: false`), every operation that
/// would contact the node, another wallet or an Epicbox server fails at
/// once with an [EpicNodeException] whose `details['reason']` is
/// `network_disabled`, and no connection is opened. That covers
/// [getChainHeight], [scan], [estimateFee], [initSend], [send], [finalize],
/// [cancelTransaction] and [startListener], and [getBalance] and
/// [getTransactions] with `refreshFromNode`. The rest, [receive] among
/// them, work from the wallet's own data.
///
/// A process holds wallets of one network at a time. The wallet library
/// keeps the network in one value per process, so while a wallet is open,
/// creating or opening one of another network throws
/// [EpicNotSupportedException].
///
/// Call [close] when you are done.
abstract interface class EpicWalletApi {
  /// The directory the wallet was opened from, as it was given.
  String get walletDir;

  /// The chain the wallet is on.
  EpicNetwork get network;

  /// Whether [close] has been called.
  bool get isClosed;

  /// Events of this wallet. A broadcast stream: listen before the action
  /// whose events you want. It ends after [EpicWalletClosed], or without it
  /// when closing the wallet in [close] failed.
  Stream<EpicWalletEvent> get events;

  /// The wallet's Epicbox address at derivation [index].
  ///
  /// The address to give a sender is its public key on the server the
  /// wallet listens on: [EpicAddressInfo.addressOn], or the `address` of
  /// the listener. A listener subscribes to index 0. Throws [ArgumentError]
  /// for an [index] that is not between 0 and 4294967295.
  Future<EpicAddressInfo> getAddress({int index = 0});

  /// The tip of the chain according to the wallet's node.
  Future<EpicChainTip> getChainHeight();

  /// The balance.
  ///
  /// With [refreshFromNode] the wallet first updates its outputs and
  /// transactions from the node. If the node cannot be reached, the stored
  /// state comes back with `refreshedFromNode` false. While the network is
  /// turned off, [refreshFromNode] throws [EpicNodeException] instead.
  /// [minimumConfirmations] is the depth an output needs to count as
  /// spendable, and must not be negative ([ArgumentError]).
  Future<EpicBalance> getBalance({
    bool refreshFromNode = true,
    int minimumConfirmations = 10,
  });

  /// Scans [blockCount] blocks of the chain from [startHeight] for the
  /// wallet's outputs, stopping at the chain tip.
  ///
  /// A restored wallet finds its funds this way. Walk the chain with it:
  /// start at 1, pass each result's `scannedHeight` as the next
  /// [startHeight], and stop once it has reached `tipHeight`. The height
  /// reached is saved as the height the wallet is confirmed to.
  ///
  /// Emits [EpicScanStarted] and [EpicScanFinished]. Throws [ArgumentError]
  /// for a negative [startHeight] or [blockCount], and [EpicNodeException]
  /// when the node cannot be read; the wallet is as it was then, and the
  /// same call can be made again.
  Future<EpicScanResult> scan({
    required int startHeight,
    required int blockCount,
  });

  /// Re-encrypts the wallet seed with [newPassword].
  ///
  /// Throws [EpicInvalidPasswordException] if [oldPassword] is wrong.
  Future<void> changePassword(String oldPassword, String newPassword);

  /// The recovery phrase, after checking [password].
  ///
  /// Throws [EpicInvalidPasswordException] if the password is wrong. The
  /// returned string cannot be wiped from memory, so keep it as briefly as
  /// you can.
  Future<String> getMnemonic(String password);

  /// Points the wallet at another node without reopening the database.
  /// Nothing contacts the node.
  ///
  /// This replaces the whole transport: [apiSecret] and [networkEnabled]
  /// are required so that a caller changing only the node has to restate
  /// them. Passing null for [apiSecret] sends no node API secret. With
  /// [networkEnabled] false the network is turned off as the class
  /// documentation describes; [nodeUrl] is still checked.
  ///
  /// Like every operation it runs in the queue, so it starts only after the
  /// operations before it. A running Epicbox listener posts to the node the
  /// wallet has when a slate arrives.
  Future<void> updateNetwork({
    required String nodeUrl,
    required String? apiSecret,
    required bool networkEnabled,
  });

  /// Computes the fee a send of [amount] would pay, without saving or
  /// locking anything.
  ///
  /// Selects inputs as [initSend] would, from the outputs the wallet knows
  /// now: it does not ask the node, so refresh with [getBalance] first.
  /// [selectionStrategyIsAll] spends every spendable output (up to 500)
  /// instead of only as many of the smallest as needed.
  ///
  /// Throws [EpicInsufficientFundsException], whose `required` and
  /// `available` say by how much, when the spendable outputs do not cover
  /// [amount] and the fee.
  Future<EpicFeeEstimate> estimateFee({
    required BigInt amount,
    int minimumConfirmations = 10,
    bool selectionStrategyIsAll = false,
  });

  /// The transaction log.
  ///
  /// With [refreshFromNode] the wallet first updates from the node; if the
  /// node cannot be reached the stored log comes back with
  /// `refreshedFromNode` false.
  Future<EpicTxList> getTransactions({bool refreshFromNode = true});

  /// Starts a send that is completed by passing slates: builds the first
  /// slate, locks its inputs and records the transaction.
  ///
  /// Give the result's `slateJson` to the recipient, who answers with the
  /// slate for [finalize]. Until then the inputs stay locked;
  /// [cancelTransaction] releases them.
  ///
  /// Throws [EpicInsufficientFundsException] when the funds do not cover
  /// the amount and the fee.
  Future<EpicSlate> initSend(EpicSendArgs args);

  /// Sends to [address], which is an `http://` or `https://` URL of a
  /// listening wallet or an Epicbox address.
  ///
  /// To a URL the transaction is completed in this one call: the slate
  /// goes to the other wallet, its answer is checked, and the transaction
  /// is finalized and posted to the node. The result is the finalized
  /// slate.
  ///
  /// To an Epicbox address the call posts the slate to [epicboxServer] (the
  /// public server when null), locks its inputs and returns the slate as
  /// it was posted. The other wallet's answer arrives at this wallet's
  /// listener, which finalizes it and posts the transaction, so a listener
  /// on the same server has to run for the send to complete: start one
  /// with [startListener]. Until the answer has come the send can be
  /// cancelled with [cancelTransaction].
  ///
  /// Throws [EpicInvalidAddressException] for an address of neither kind
  /// and [EpicHttpException] when the other wallet or the Epicbox server
  /// cannot be reached or refuses the slate; nothing is locked then.
  ///
  /// A send to a URL can also fail after the other wallet has answered,
  /// when the wallet has recorded the transaction and locked its inputs:
  /// with [EpicNodeException] when the node does not take the finalized
  /// transaction, or with another [EpicException] when the answer does not
  /// verify. Such an exception has a `slateId`, and the send stays in the
  /// wallet, unconfirmed, until [cancelTransaction] is called with that
  /// id.
  Future<EpicSlate> send(
    EpicSendArgs args, {
    required String address,
    EpicboxServer? epicboxServer,
  });

  /// Receives a sender's slate: adds this wallet's output and signature and
  /// records the incoming transaction.
  ///
  /// [slateJson] is the slate the sender handed over. Give the result's
  /// `slateJson` back to the sender. Nothing contacts the node.
  ///
  /// Throws [EpicSlateException] for JSON that is not a slate and
  /// [EpicTransactionException] for a slate this wallet received before.
  Future<EpicSlate> receive(String slateJson);

  /// Finalizes a send with the recipient's answer and posts the
  /// transaction to the node.
  ///
  /// [slateJson] is the slate the recipient handed back.
  /// A transaction the node does not take is still finalized in the
  /// wallet: the call succeeds with `posted` false and the node's answer in
  /// `postError`.
  ///
  /// Throws [EpicNotFoundException] for a slate this wallet did not start
  /// or has already finalized.
  Future<EpicFinalizeResult> finalize(String slateJson);

  /// Cancels a transaction that is not on the chain and unlocks its
  /// inputs. Give [txId] or [slateId].
  ///
  /// The wallet asks the node first, so that a transaction that has
  /// confirmed meanwhile is not cancelled; without the node it throws
  /// [EpicNodeException]. Throws [EpicNotFoundException] for an unknown
  /// transaction and [EpicTransactionException] for one that cannot be
  /// cancelled. Throws [ArgumentError] for a negative [txId].
  Future<void> cancelTransaction({int? txId, String? slateId});

  /// Starts this wallet's Epicbox listener on [epicboxServer] (the public
  /// server when null) and returns once it is subscribed to the wallet's
  /// address.
  ///
  /// While it runs the wallet receives what is sent to its address there,
  /// and the answers to its own sends are finalized and posted.
  ///
  /// A wallet has one listener. One that has ended is replaced; while
  /// another is alive this throws [EpicWalletBusyException] with its
  /// `listenerId`, and [EpicWalletBackend.stopListener] has to stop that
  /// one first.
  ///
  /// Throws [EpicHttpException] with the reason when the listener ends
  /// before it is subscribed, as it does when the server cannot be reached,
  /// or is not subscribed in time. A listener does not reconnect: it ends
  /// when its connection does, so check
  /// [EpicWalletBackend.listenerStatus] from time to time and start again
  /// when it has exited.
  ///
  /// Closing the wallet stops its listener.
  Future<EpicListenerInfo> startListener({EpicboxServer? epicboxServer});

  /// This wallet's Epicbox listener, or null when it has none.
  ///
  /// It can be one that has ended and was not stopped yet:
  /// [EpicWalletBackend.listenerStatus] tells. A direct call that does not
  /// wait in the queue.
  EpicListenerInfo? currentListener();

  /// Closes the wallet.
  ///
  /// Safe to call more than once: every call returns the same future. In
  /// order, it
  /// 1. marks the wallet closed, so new calls throw [StateError],
  /// 2. waits for the operations already queued, ignoring their errors,
  /// 3. releases what the backend holds for this wallet,
  /// 4. closes the wallet, emits [EpicWalletClosed] if that worked, and
  ///    then closes the [events] stream.
  ///
  /// A wallet the backend no longer knows (it was closed some other way)
  /// counts as closed, and step 4 completes as usual.
  ///
  /// If closing the wallet fails for another reason, the returned future
  /// completes with the error, nothing is emitted and the [events] stream
  /// stays open. The wallet still refuses new calls, and calling [close]
  /// again tries step 4 again.
  ///
  /// The wallet's Epicbox listener is told to stop and ends within a
  /// second, unless it is still connecting, which it gives up after half a
  /// minute at most, or in the middle of a slate, which it finishes
  /// first. Until it has ended it keeps the wallet directory: opening the
  /// wallet again then throws [EpicWalletBusyException]. Without a
  /// listener the directory is free when the returned future completes.
  ///
  /// The [events] stream is closed without waiting for its listeners, so a
  /// paused listener cannot stall this future.
  Future<void> close();
}
