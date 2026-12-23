import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:isolate';

import 'package:meta/meta.dart';
import 'package:epic_native/codec.dart';
import 'package:epic_native/epic.dart';

import '../ffi/bindings.g.dart' as bindings;
import '../ffi/memory.dart';
import 'epic_native_backend.dart';

/// A typed client for one open EPIC wallet: the [EpicWalletApi] of the native
/// backend. The wallet-less operations are static members here, and
/// [EpicNativeBackend] offers them as a [EpicWalletBackend].
///
/// The native library is synchronous, so every wallet operation runs in a
/// short-lived isolate. Operations of one client run one after another in
/// the order they were called; [startListener] is the one exception,
/// because it takes no wallet lock and should not wait behind a long scan.
/// Amounts are `BigInt` base units; see `formatEpic` and `parseEpic`.
///
/// Errors reach the caller in three ways:
/// - A bad argument ([ArgumentError]: a negative or out of range number, an
///   amount that does not fit the native argument) and use after [close]
///   ([StateError]) are thrown synchronously, before a future exists. They
///   are programming errors, so they do not reach a `catchError` on the
///   returned future. The one bad argument found later is a string with
///   U+0000: it is rejected where it is converted, inside the operation, so
///   its [ArgumentError] arrives through the future.
/// - Everything the native library reports arrives as a [EpicException]
///   through the returned future.
/// - Native output that does not have the documented shape surfaces as a
///   [FormatException], also through the returned future. It means a
///   mismatch between this package and the library, not a wallet problem.
///
/// A queued operation runs whether or not anyone awaits its future, and the
/// queue goes on to the next one when it fails. Its error is only
/// observable through its own future: the queue handles every result, so a
/// failed call that nobody awaits does not reach the zone's uncaught-error
/// handler either. Await the future, or attach a handler, for any call
/// whose failure matters.
///
/// Call [close] when you are done. A client that is dropped without it is
/// closed by a native finalizer when it is garbage collected, but the
/// directory may stay busy until any operation still running has returned.
/// Its [events] stream is then closed too, without [EpicWalletClosed].
class EpicWalletClient implements EpicWalletApi, Finalizable {
  /// Wraps a native wallet [handle].
  ///
  /// Only for code that obtains a handle by other means, such as the test
  /// harness. Use [create] or [open] otherwise. The client takes ownership
  /// of the handle and closes it.
  ///
  /// The native finalizer gets the handle as its pointer token, and on a
  /// 32-bit platform a pointer holds only 32 bits. A handle above
  /// 4294967295 is therefore closed at once and [StateError] is thrown,
  /// rather than leaving a finalizer that would close the wrong handle.
  /// Handles start at 1 and grow by one per successful open, so this takes
  /// 2^32 opens in one process.
  @internal
  EpicWalletClient.fromHandle({
    required int handle,
    required this.walletDir,
    required this.network,
  }) : _handle = handle {
    if (sizeOf<Pointer<Void>>() == 4 && handle > 0xFFFFFFFF) {
      try {
        unwrapFfiResult(bindings.epic_wallet_close(handle));
      } on EpicException {
        // Nothing more can be done with it.
      }
      throw StateError(
        'wallet handle $handle does not fit the native finalizer token on '
        'this 32-bit platform',
      );
    }
    _finalizer.attach(this, Pointer<Void>.fromAddress(handle), detach: this);
    _eventsFinalizer.attach(this, WeakReference(_events), detach: this);
  }

  /// Calls `epic_wallet_close_finalizer` with the handle as the token. A
  /// handle is a non-zero 64-bit number, so it is stored in the pointer
  /// itself and nothing is allocated.
  static final NativeFinalizer _finalizer = NativeFinalizer(
    bindings.addresses.epic_wallet_close_finalizer,
  );

  /// Closes the [events] stream of a client that was garbage collected
  /// without [close], so a listener that still holds its subscription gets
  /// the done event. The native handle is not touched here: [_finalizer]
  /// still closes it. This only releases the Dart side of the stream.
  ///
  /// The token is a weak reference. A subscription's callbacks may refer to
  /// the client, and a finalizer token that reaches the client keeps it
  /// alive forever, which would stop [_finalizer] from running too. If the
  /// controller is gone by then, nobody held a subscription and there is
  /// nothing to close.
  static final Finalizer<WeakReference<StreamController<EpicWalletEvent>>>
  _eventsFinalizer = Finalizer((ref) {
    final controller = ref.target;
    if (controller != null && !controller.isClosed) {
      unawaited(controller.close());
    }
  });

  // Static members ----------------------------------------------------------

  /// Sets up native logging to stderr and a panic hook that logs panics.
  ///
  /// [level] is one of `trace`, `debug`, `info`, `warn`, `error` and `off`.
  /// It is a direct call that may be repeated: later calls only change the
  /// level. Throws [EpicInvalidArgumentException] for an unknown level.
  static void initLogs({String level = 'info'}) {
    usingSecretArena((arena) {
      unwrapFfiResult(bindings.epic_init_logs(toCString(level, arena)));
    });
  }

  /// Generates a new BIP39 mnemonic of [wordCount] words (12, 15, 18, 21 or
  /// 24).
  ///
  /// Throws [EpicInvalidArgumentException] for any other count, and
  /// [ArgumentError] for a count that is not between 0 and 4294967295.
  static Future<String> generateMnemonic({int wordCount = 24}) {
    final nativeWordCount = requireU32(wordCount, 'wordCount');
    return Isolate.run(() {
      final json = decodeJsonObject(
        unwrapFfiResult(bindings.epic_mnemonic_generate(nativeWordCount)),
      );
      return readString(json['mnemonic'], 'mnemonic');
    });
  }

  /// Checks a mnemonic. A bad phrase is a result with `valid` false, not an
  /// error.
  static Future<EpicMnemonicValidation> validateMnemonic(String mnemonic) =>
      Isolate.run(() {
        return usingSecretArena((arena) {
          final json = decodeJsonObject(
            unwrapFfiResult(
              bindings.epic_mnemonic_validate(toCStringSecret(mnemonic, arena)),
            ),
          );
          return EpicMnemonicValidation.fromJson(json);
        });
      });

  /// Checks [address] for [network].
  ///
  /// Accepts an Epicbox address (a public key, with or without `epicbox://`
  /// and with or without `@` and a relay) and an `http(s)` URL. Throws
  /// [EpicInvalidAddressException] for anything else, including an Epicbox
  /// address of the other network.
  static Future<EpicAddressValidation> validateAddress(
    String address,
    EpicNetwork network,
  ) {
    final networkValue = network.value;
    return Isolate.run(() => _validateAddress(address, networkValue));
  }

  /// [validateAddress] on the calling isolate.
  ///
  /// The native check is stateless and takes microseconds, so it can back a
  /// synchronous validator such as Stack Wallet's
  /// `CryptoCurrency.validateAddress`. Same results and exceptions as
  /// [validateAddress].
  static EpicAddressValidation validateAddressSync(
    String address,
    EpicNetwork network,
  ) => _validateAddress(address, network.value);

  static EpicAddressValidation _validateAddress(String address, int network) =>
      usingSecretArena((arena) {
        final json = decodeJsonObject(
          unwrapFfiResult(
            bindings.epic_address_validate(toCString(address, arena), network),
          ),
        );
        return EpicAddressValidation.fromJson(json);
      });

  /// Asks a node for its version and chain tip without a wallet.
  ///
  /// It is stateless, so no wallet's [EpicWalletConfig.networkEnabled]
  /// applies to it. [network] is the network the caller works with; the
  /// node is not checked against it.
  ///
  /// Throws [EpicNodeException] when it cannot be reached and
  /// [EpicInvalidArgumentException] for a bad URL.
  static Future<EpicNodeInfo> testNodeConnection({
    required String nodeUrl,
    String? apiSecret,
    required EpicNetwork network,
  }) {
    final networkValue = network.value;
    return Isolate.run(() {
      return usingSecretArena((arena) {
        final json = decodeJsonObject(
          unwrapFfiResult(
            bindings.epic_node_test_connection(
              toCString(nodeUrl, arena),
              toCStringSecretOrNull(apiSecret, arena),
              networkValue,
            ),
          ),
        );
        return EpicNodeInfo.fromJson(json);
      });
    });
  }

  /// Creates a wallet in `<config.walletDir>/wallet_data` and opens it.
  ///
  /// With a null [mnemonic] a new 24-word seed is generated; otherwise the
  /// 12 to 24 word phrase is used. Nothing contacts the node, and nothing
  /// is scanned: a restored wallet finds its funds with [scan].
  ///
  /// Throws [EpicWalletExistsException] if the directory already holds a
  /// wallet, [EpicInvalidMnemonicException] for a bad phrase and
  /// [EpicInvalidArgumentException] for a bad configuration.
  ///
  /// Throws [EpicWalletBusyException] when another wallet in this process
  /// holds the directory, or one that was closed is still finishing a call.
  /// The error is reported as it is and never retried. Close the other
  /// client, reuse it, or let the caller decide whether to wait.
  static Future<EpicWalletClient> create({
    required EpicWalletConfig config,
    String? mnemonic,
    required String password,
  }) async {
    final configJson = jsonEncode(config.toJson());
    final handle = await Isolate.run(() {
      return usingSecretArena((arena) {
        final json = decodeJsonObject(
          unwrapFfiResult(
            bindings.epic_wallet_create(
              toCStringSecret(configJson, arena),
              toCStringSecretOrNull(mnemonic, arena),
              toCStringSecret(password, arena),
            ),
          ),
        );
        return readInt(json['handle'], 'handle');
      });
    });
    return EpicWalletClient.fromHandle(
      handle: handle,
      walletDir: config.walletDir,
      network: config.network,
    );
  }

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
  static Future<EpicWalletClient> open({
    required EpicWalletConfig config,
    required String password,
  }) async {
    final configJson = jsonEncode(config.toJson());
    final handle = await Isolate.run(() {
      return usingSecretArena((arena) {
        final json = decodeJsonObject(
          unwrapFfiResult(
            bindings.epic_wallet_open(
              toCStringSecret(configJson, arena),
              toCStringSecret(password, arena),
            ),
          ),
        );
        return readInt(json['handle'], 'handle');
      });
    });
    return EpicWalletClient.fromHandle(
      handle: handle,
      walletDir: config.walletDir,
      network: config.network,
    );
  }

  /// Deletes `<walletDir>/wallet_data` and everything in it. `walletDir`
  /// itself stays. A directory without a wallet counts as already deleted.
  ///
  /// This cannot delete a wallet that a client has open: close the client
  /// first. Throws [EpicWalletBusyException] if an open wallet in this
  /// process, or a closed one with a call still running, holds the
  /// directory. Nothing is deleted then, and the error is never retried.
  static Future<void> delete({required String walletDir}) => Isolate.run(() {
    usingSecretArena((arena) {
      unwrapFfiResult(
        bindings.epic_wallet_delete(toCString(walletDir, arena), 0),
      );
    });
  });

  /// Encodes slate JSON as a plain Slatepack for [network] without a
  /// wallet. Encrypting one takes a wallet: [encodeSlatepack].
  static Future<EpicSlatepack> encodeSlatepackWithoutWallet(
    String slateJson,
    EpicNetwork network,
  ) => _encodeSlatepack(0, network.value, slateJson, null);

  /// Reads a plain Slatepack for [network] without a wallet.
  ///
  /// An encrypted Slatepack throws [EpicSlateException], because only a
  /// wallet can decrypt it.
  static Future<EpicSlatepackInfo> decodeSlatepackWithoutWallet(
    String armored,
    EpicNetwork network,
  ) => _decodeSlatepack(0, network.value, armored);

  /// The Epicbox listener registered in this process, or null.
  ///
  /// It can be one this isolate did not start, left over from before a hot
  /// restart, and it can be one that has ended and was not stopped yet. A
  /// direct call that does not wait.
  static EpicListenerInfo? currentListener() => EpicListenerInfo.fromJson(
    decodeJsonObject(unwrapFfiResult(bindings.epic_listener_current())),
  );

  /// What the listener with this id is doing. An id that names no listener
  /// reads as [EpicListenerStatus.exited]. A direct call that does not wait.
  static EpicListenerStatus listenerStatus(int listenerId) {
    final json = decodeJsonObject(
      unwrapFfiResult(
        bindings.epic_listener_status(requireU64(listenerId, 'listenerId')),
      ),
    );
    return EpicListenerStatus.parse(readString(json['status'], 'status'));
  }

  /// Stops the listener with this id and waits up to ten seconds for it to
  /// end. An id that names no listener counts as stopped.
  ///
  /// When the result's `stopped` is false the listener is still ending and
  /// stays registered; call this again to wait again.
  static Future<EpicListenerStop> stopListener(int listenerId) {
    final nativeId = requireU64(listenerId, 'listenerId');
    return Isolate.run(() {
      final json = decodeJsonObject(
        unwrapFfiResult(bindings.epic_listener_stop(nativeId)),
      );
      return EpicListenerStop.fromJson(json);
    });
  }

  // Instance members --------------------------------------------------------

  @override
  final String walletDir;

  @override
  final EpicNetwork network;

  final int _handle;
  final StreamController<EpicWalletEvent> _events =
      StreamController<EpicWalletEvent>.broadcast();
  bool _closed = false;
  Future<void>? _closing;

  /// The end of the operation queue. It never completes with an error: each
  /// caller gets its own result, and the queue only needs to know when the
  /// operation has settled.
  Future<void> _tail = Future<void>.value();

  @override
  bool get isClosed => _closed;

  @override
  Stream<EpicWalletEvent> get events => _events.stream;

  /// The native handle. For the test harness only.
  @internal
  int get nativeHandle {
    _ensureOpen();
    return _handle;
  }

  /// Runs [operation] after everything queued before it. For the test
  /// harness only.
  ///
  /// [operation] runs even if the returned future is never awaited. Its
  /// error is only observable through that future, and the queue carries on
  /// after it.
  @internal
  Future<T> runQueued<T>(Future<T> Function() operation) {
    _ensureOpen();
    return _enqueue(operation);
  }

  void _ensureOpen() {
    if (_closed) throw StateError('EpicWalletClient is closed');
  }

  void _emit(EpicWalletEvent event) {
    if (!_events.isClosed) _events.add(event);
  }

  /// Chains [operation] behind the previous one. A failure goes to the
  /// caller of this operation only; the queue carries on.
  Future<T> _enqueue<T>(Future<T> Function() operation) {
    final result = _tail.then((_) => operation());
    // The callbacks below call a method of this client, so the pending
    // future chain refers to it. That keeps the Finalizable reachable while
    // an operation is queued or running, so the native finalizer cannot
    // close the handle under a call the caller still waits for. The queued
    // closures themselves hold only the handle, so without this a client
    // that was dropped with work queued could be collected.
    _tail = result.then<void>(
      (_) => _keepAlive(),
      onError: (Object _) => _keepAlive(),
    );
    return result;
  }

  /// Does nothing. It only gives the callbacks in [_enqueue] a reference to
  /// this client.
  void _keepAlive() {}

  @override
  Future<EpicAddressInfo> getAddress() {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _getAddress(handle));
  }

  @override
  Future<EpicChainTip> getChainHeight() {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _getChainHeight(handle));
  }

  @override
  Future<EpicBalance> getBalance({
    bool refreshFromNode = true,
    int minimumConfirmations = 10,
  }) {
    _ensureOpen();
    final nativeConfirmations = requireU64(
      minimumConfirmations,
      'minimumConfirmations',
    );
    final handle = _handle;
    return _enqueue(
      () => _getBalance(handle, refreshFromNode, nativeConfirmations),
    );
  }

  @override
  Future<EpicScanResult> scan({
    required int startHeight,
    required int blockCount,
  }) {
    _ensureOpen();
    final nativeStartHeight = requireU64(startHeight, 'startHeight');
    final nativeBlockCount = requireU64(blockCount, 'blockCount');
    final handle = _handle;
    return _enqueue(() async {
      // close() lets the queue drain, and a scan that was still waiting
      // then has no reason to start.
      if (_closed) {
        throw StateError('EpicWalletClient was closed before the scan ran');
      }
      _emit(
        EpicScanStarted(
          startHeight: nativeStartHeight,
          blockCount: nativeBlockCount,
        ),
      );
      try {
        final result = await _scan(handle, nativeStartHeight, nativeBlockCount);
        _emit(EpicScanFinished(result: result));
        return result;
      } catch (error, stackTrace) {
        _emit(EpicScanFinished(error: error, stackTrace: stackTrace));
        rethrow;
      }
    });
  }

  @override
  Future<void> changePassword(String oldPassword, String newPassword) {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _changePassword(handle, oldPassword, newPassword));
  }

  @override
  Future<String> getMnemonic(String password) {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _getMnemonic(handle, password));
  }

  @override
  Future<void> updateNetwork({
    required String nodeUrl,
    required String? apiSecret,
    required bool networkEnabled,
  }) {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(
      () => _updateNetwork(handle, nodeUrl, apiSecret, networkEnabled),
    );
  }

  @override
  Future<EpicFeeEstimate> estimateFee({
    required BigInt amount,
    int minimumConfirmations = 10,
    bool selectionStrategyIsAll = false,
  }) {
    _ensureOpen();
    final nativeAmount = amountToNative(amount);
    final nativeConfirmations = requireU64(
      minimumConfirmations,
      'minimumConfirmations',
    );
    final handle = _handle;
    return _enqueue(
      () => _estimateFee(
        handle,
        nativeAmount,
        nativeConfirmations,
        selectionStrategyIsAll,
      ),
    );
  }

  @override
  Future<EpicTxList> getTransactions({bool refreshFromNode = true}) {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _getTransactions(handle, refreshFromNode));
  }

  @override
  Future<EpicSlate> initSend(EpicSendArgs args) {
    _ensureOpen();
    final argsJson = jsonEncode(args.toJson());
    final handle = _handle;
    return _enqueue(() => _initSend(handle, argsJson));
  }

  @override
  Future<EpicSlate> send(EpicSendArgs args, {required String address}) {
    _ensureOpen();
    final argsJson = jsonEncode(<String, Object?>{
      ...args.toJson(),
      'address': address,
    });
    final handle = _handle;
    return _enqueue(() => _send(handle, argsJson));
  }

  @override
  Future<EpicSlate> receive(String slateJson) {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _receive(handle, slateJson));
  }

  @override
  Future<EpicFinalizeResult> finalize(String slateJson) {
    _ensureOpen();
    final handle = _handle;
    return _enqueue(() => _finalize(handle, slateJson));
  }

  @override
  Future<void> cancelTransaction({int? txId, String? slateId}) {
    _ensureOpen();
    final nativeTxId = txIdToNative(txId);
    final handle = _handle;
    return _enqueue(() => _cancelTransaction(handle, nativeTxId, slateId));
  }

  @override
  Future<EpicSlatepack> encodeSlatepack(String slateJson, {String? recipient}) {
    _ensureOpen();
    final handle = _handle;
    final networkValue = network.value;
    return _enqueue(
      () => _encodeSlatepack(handle, networkValue, slateJson, recipient),
    );
  }

  @override
  Future<EpicSlatepackInfo> decodeSlatepack(String armored) {
    _ensureOpen();
    final handle = _handle;
    final networkValue = network.value;
    return _enqueue(() => _decodeSlatepack(handle, networkValue, armored));
  }

  /// Starts the Epicbox listener as [EpicWalletApi.startListener] describes.
  ///
  /// The native start returns at once. This then reads the listener's
  /// status every 100 ms and returns once it has read `running` for
  /// [settleTime] without a break. A listener that exits meanwhile, or one
  /// that is not running when [startTimeout] is over, is stopped again and
  /// the call throws [EpicHttpException]. Its `details` hold the
  /// `listener_id`, and `stopped` false when the listener was still ending
  /// after the stop: [stopListener] has to be called again then, before
  /// another start.
  ///
  /// It does not wait in the operation queue, so it also works while a
  /// scan runs. Throws [ArgumentError] unless [epicboxPort] is null or between
  /// 1 and 65535.
  @override
  Future<EpicListenerInfo> startListener({
    String? epicboxDomain,
    int? epicboxPort,
    Duration startTimeout = const Duration(seconds: 10),
    Duration settleTime = const Duration(seconds: 2),
  }) {
    _ensureOpen();
    if (epicboxPort != null && (epicboxPort < 1 || epicboxPort > 0xFFFF)) {
      throw ArgumentError.value(epicboxPort, 'epicboxPort', 'not between 1 and 65535');
    }
    return _startAndAwaitListener(
      epicboxDomain,
      epicboxPort ?? 0,
      startTimeout,
      settleTime,
    );
  }

  // An instance method, so the client stays reachable, and its handle open,
  // until the start has settled.
  Future<EpicListenerInfo> _startAndAwaitListener(
    String? epicboxDomain,
    int nativePort,
    Duration startTimeout,
    Duration settleTime,
  ) async {
    final listener = await _startListener(_handle, epicboxDomain, nativePort);
    var failure = await _waitForListener(listener.id, startTimeout, settleTime);
    if (failure == null) {
      _keepAlive();
      return listener;
    }
    final stop = await stopListener(listener.id);
    if (stop.error != null) failure = '$failure: ${stop.error}';
    throw EpicException.fromJson(
      19,
      jsonEncode(<String, Object?>{
        'code': 19,
        'message': failure,
        'details': <String, Object?>{
          'listener_id': listener.id,
          'stopped': stop.stopped,
        },
      }),
    );
  }

  /// Returns null once the listener has run for [settleTime], or why it is
  /// not running.
  static Future<String?> _waitForListener(
    int listenerId,
    Duration startTimeout,
    Duration settleTime,
  ) async {
    final clock = Stopwatch()..start();
    Duration? runningSince;
    while (true) {
      final status = listenerStatus(listenerId);
      final now = clock.elapsed;
      if (status == EpicListenerStatus.exited) {
        return 'the Epicbox listener ended while starting';
      }
      if (status == EpicListenerStatus.running) {
        runningSince ??= now;
        if (now - runningSince >= settleTime) return null;
      } else {
        runningSince = null;
      }
      if (runningSince == null && now >= startTimeout) {
        return 'the Epicbox listener did not start within '
            '${startTimeout.inMilliseconds} ms';
      }
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
  }

  /// Closes the wallet as [EpicWalletApi.close] describes. Releasing the
  /// backend's hold means detaching the native finalizer and the [events]
  /// finalizer; closing the wallet means closing the native handle.
  @override
  Future<void> close() => _closing ??= _close();

  Future<void> _close() async {
    _closed = true;
    final handle = _handle;
    // Nothing new can be queued after _closed is set. What is queued runs
    // to its end first, so no call is cut off half way.
    await _tail;
    try {
      await _closeHandle(handle);
    } on EpicInvalidHandleException {
      // The library no longer knows the handle, so the wallet is closed
      // already and there is nothing left to release.
    } catch (_) {
      // The handle may still be open. Both finalizers stay attached, so a
      // client that is dropped now is still cleaned up, and the next
      // close() tries again instead of returning this failure for ever.
      _closing = null;
      rethrow;
    }
    _finalizer.detach(this);
    _eventsFinalizer.detach(this);
    _emit(const EpicWalletClosed());
    // Not awaited: a broadcast controller finishes closing only when every
    // subscription has received the done event, and a paused one (an
    // `await for` body that calls close(), a StreamQueue) never does.
    unawaited(_events.close());
  }

  // Isolate helpers ---------------------------------------------------------
  //
  // Each one is static, takes only numbers, booleans and strings, and builds
  // its Isolate.run closure from those alone. A closure made in an instance
  // method could drag `this` (a Finalizable with a StreamController) into
  // the message, and Isolate.run rejects that.

  static Future<EpicAddressInfo> _getAddress(int handle) => Isolate.run(() {
    final json = decodeJsonObject(
      unwrapFfiResult(bindings.epic_wallet_get_address(handle)),
    );
    return EpicAddressInfo.fromJson(json);
  });

  static Future<EpicChainTip> _getChainHeight(int handle) => Isolate.run(() {
    final json = decodeJsonObject(
      unwrapFfiResult(bindings.epic_wallet_get_chain_height(handle)),
    );
    return EpicChainTip.fromJson(json);
  });

  static Future<EpicBalance> _getBalance(
    int handle,
    bool refreshFromNode,
    int minConfirms,
  ) => Isolate.run(() {
    final json = decodeJsonObject(
      unwrapFfiResult(
        bindings.epic_wallet_get_balance(handle, refreshFromNode, minConfirms),
      ),
    );
    return EpicBalance.fromJson(json);
  });

  static Future<EpicScanResult> _scan(
    int handle,
    int startHeight,
    int blockCount,
  ) => Isolate.run(() {
    final json = decodeJsonObject(
      unwrapFfiResult(
        bindings.epic_wallet_scan(handle, startHeight, blockCount),
      ),
    );
    return EpicScanResult.fromJson(json);
  });

  static Future<void> _changePassword(
    int handle,
    String oldPassword,
    String newPassword,
  ) => Isolate.run(() {
    usingSecretArena((arena) {
      unwrapFfiResult(
        bindings.epic_wallet_change_password(
          handle,
          toCStringSecret(oldPassword, arena),
          toCStringSecret(newPassword, arena),
        ),
      );
    });
  });

  static Future<String> _getMnemonic(int handle, String password) =>
      Isolate.run(() {
        return usingSecretArena((arena) {
          final json = decodeJsonObject(
            unwrapFfiResult(
              bindings.epic_wallet_get_mnemonic(
                handle,
                toCStringSecret(password, arena),
              ),
            ),
          );
          return readString(json['mnemonic'], 'mnemonic');
        });
      });

  static Future<void> _updateNetwork(
    int handle,
    String nodeUrl,
    String? apiSecret,
    bool networkEnabled,
  ) => Isolate.run(() {
    usingSecretArena((arena) {
      unwrapFfiResult(
        bindings.epic_wallet_update_network(
          handle,
          toCString(nodeUrl, arena),
          toCStringSecretOrNull(apiSecret, arena),
          networkEnabled,
        ),
      );
    });
  });

  static Future<EpicFeeEstimate> _estimateFee(
    int handle,
    int amount,
    int minConfirms,
    bool selectionStrategyIsAll,
  ) => Isolate.run(() {
    final json = decodeJsonObject(
      unwrapFfiResult(
        bindings.epic_tx_estimate_fee(
          handle,
          amount,
          minConfirms,
          selectionStrategyIsAll,
        ),
      ),
    );
    return EpicFeeEstimate.fromJson(json);
  });

  static Future<EpicTxList> _getTransactions(int handle, bool refreshFromNode) =>
      Isolate.run(() {
        final json = decodeJsonObject(
          unwrapFfiResult(bindings.epic_txs_get(handle, refreshFromNode)),
        );
        return EpicTxList.fromJson(json);
      });

  static Future<EpicSlatepackInfo> _decodeSlatepack(
    int handle,
    int networkValue,
    String armored,
  ) => Isolate.run(() {
    return usingSecretArena((arena) {
      final json = decodeJsonObject(
        unwrapFfiResult(
          bindings.epic_slatepack_decode(
            handle,
            networkValue,
            toCString(armored, arena),
          ),
        ),
      );
      return EpicSlatepackInfo.fromJson(json);
    });
  });

  static Future<EpicSlatepack> _encodeSlatepack(
    int handle,
    int networkValue,
    String slateJson,
    String? recipient,
  ) => Isolate.run(() {
    return usingSecretArena((arena) {
      final json = decodeJsonObject(
        unwrapFfiResult(
          bindings.epic_slatepack_encode(
            handle,
            networkValue,
            toCString(slateJson, arena),
            toCStringOrNull(recipient, arena),
          ),
        ),
      );
      return EpicSlatepack.fromJson(json);
    });
  });

  static Future<EpicSlate> _initSend(int handle, String argsJson) =>
      Isolate.run(() {
        return usingSecretArena((arena) {
          final json = decodeJsonObject(
            unwrapFfiResult(
              bindings.epic_tx_init_send(handle, toCString(argsJson, arena)),
            ),
          );
          return EpicSlate.fromJson(json);
        });
      });

  static Future<EpicSlate> _send(int handle, String argsJson) => Isolate.run(() {
    return usingSecretArena((arena) {
      final json = decodeJsonObject(
        unwrapFfiResult(
          bindings.epic_tx_send(handle, toCString(argsJson, arena)),
        ),
      );
      return EpicSlate.fromJson(json);
    });
  });

  static Future<EpicSlate> _receive(int handle, String slateJson) =>
      Isolate.run(() {
        return usingSecretArena((arena) {
          final json = decodeJsonObject(
            unwrapFfiResult(
              bindings.epic_tx_receive(handle, toCString(slateJson, arena)),
            ),
          );
          return EpicSlate.fromJson(json);
        });
      });

  static Future<EpicFinalizeResult> _finalize(int handle, String slateJson) =>
      Isolate.run(() {
        return usingSecretArena((arena) {
          final json = decodeJsonObject(
            unwrapFfiResult(
              bindings.epic_tx_finalize(handle, toCString(slateJson, arena)),
            ),
          );
          return EpicFinalizeResult.fromJson(json);
        });
      });

  static Future<void> _cancelTransaction(
    int handle,
    int txId,
    String? slateId,
  ) => Isolate.run(() {
    usingSecretArena((arena) {
      unwrapFfiResult(
        bindings.epic_tx_cancel(handle, txId, toCStringOrNull(slateId, arena)),
      );
    });
  });

  static Future<EpicListenerInfo> _startListener(
    int handle,
    String? epicboxDomain,
    int epicboxPort,
  ) => Isolate.run(() {
    return usingSecretArena((arena) {
      final json = decodeJsonObject(
        unwrapFfiResult(
          bindings.epic_listener_start(
            handle,
            toCStringOrNull(epicboxDomain, arena),
            epicboxPort,
          ),
        ),
      );
      final listener = EpicListenerInfo.fromJson(json);
      if (listener == null) {
        throw FormatException('"listener_id" is missing', json);
      }
      return listener;
    });
  });

  static Future<void> _closeHandle(int handle) => Isolate.run(() {
    unwrapFfiResult(bindings.epic_wallet_close(handle));
  });
}
